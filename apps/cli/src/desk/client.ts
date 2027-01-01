/**
 * desk가 스튜디오에 붙는 손님. 터미널·관문·게이트는 모두 스튜디오가 하고, desk는 API만 부른다(ADR-183).
 *
 * 인증: 개인 PC 모드의 터미널 통로는 `jangseung launch`로 띄운 서버가 만든 로컬 토큰 쿠키를 요구한다(ADR-173 덧붙임).
 * desk는 같은 사용자로 돌므로 그 파일(0600)을 읽어 쿠키로 싣는다. 이 컴퓨터의 스튜디오에는 유닉스 소켓으로 붙고(ADR-381),
 * 소켓이 없으면(옛 판, `--port`) 이 컴퓨터 주소(127.0.0.1)만 쓴다 —
 * 스튜디오가 터미널 통로를 이 컴퓨터 주소로 온 요청에만 열기 때문이다. Origin은 싣지 않는다(같은 출처 검사는 Origin이 없으면 지난다)
 */
import { readFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import type { ActivityLogView, DeskQaRun, DeskQaStart, DeskRepoList, DeskService, DeskSessionEvent, DeskSubmission, CheckpointEvidenceView } from './types';
import type { LiveChangesView } from './changes';
import type { FolderListingView, FolderProposalView } from './folder';
import type { DeskPlan } from './plans';
import type { DeskAccount, DeskAccountLimits, DeskItem, DeskAccountStatus, DeskDocEntry, DeskFleet, DeskFleetCandidate, DeskLoginProgress, DeskLoginStart, DeskOverview, DeskPhonePairing, DeskPhoneView, DeskPreview, DeskProject, DeskProjectStatus, DeskRequirements, DeskRequirementsDraft, DeskRules, DeskRulesView, DeskSpend, DeskStartResult, DeskTerminalMessage, DeskTests } from './types';
import { HEALTH_PATH, isAlive, isBStudioHealth, portInUse, probe, studioOrigin } from '../commands/launch';
import { isSessionCookiePair } from './remote';
import { isOwnSocket, socketFetch, studioSocketPath, type SocketRequest } from '../studio-socket';
import { cleanText } from './screen';
import type { RecordsReport, RecordsStats } from './records';
import type { DetailExportPreview, DetailExportResult, DetailSnapshot } from './session-detail';
import { pickCachePath } from '@jangseung/spec/data-dirs';
import { readEnv } from '@jangseung/spec/env';

const LOCAL_TOKEN_COOKIE = 'b_studio_local';
/** 터미널 입력 한 번의 크기. 스튜디오의 상한(256KiB)보다 작게 나눠 보낸다 */
export const INPUT_CHUNK = 64 * 1024;

/** 스튜디오가 오류로 답했다. status로 까닭을 나눈다(409: 멈춘 세션 등) */
export class StudioRequestError extends Error {
  readonly status: number;
  constructor(message: string, status: number) {
    super(message);
    this.status = status;
  }
}

export interface StudioConnection {
  /** 브라우저로도 열 수 있는 주소. 소켓으로만 듣는 서버면 빈 글이다 */
  origin: string;
  /** 있으면 모든 요청을 이 유닉스 소켓으로 보낸다 */
  socket?: string;
  token: string;
  /** 인증을 켠 서버에 로그인해 받은 세션 쿠키(`이름=값`). 있으면 로컬 토큰 쿠키 대신 싣는다 */
  cookie?: string;
  /** 로그인한 세션 쿠키를 서버가 401로 거절했을 때 부른다(저장된 로그인을 지우는 데 쓴다) */
  onUnauthorized?: () => void;
}

export function launchDir(env: Record<string, string | undefined>): string {
  return pickCachePath(env.HOME ?? homedir(), 'launch');
}

export const STUDIO_OFF = '스튜디오가 꺼져 있습니다. 켭니다: jangseung';

/** launch가 남긴 PID 파일. 없거나 깨졌거나 포트가 없으면 없다 */
async function launchedStudio(env: Record<string, string | undefined>): Promise<{ pid?: number; port: number } | undefined> {
  const raw = await readFile(path.join(launchDir(env), 'studio.pid'), 'utf8').catch(() => '');
  try {
    const { pid, port } = JSON.parse(raw) as { pid?: unknown; port?: unknown };
    return typeof port === 'number' ? { port, ...(typeof pid === 'number' ? { pid } : {}) } : undefined;
  } catch {
    return undefined;
  }
}

/**
 * 띄워 둔 스튜디오를 찾는다: 포트를 적었으면 그 포트, 아니면 유닉스 소켓, 소켓에 듣는 서버가 없으면(옛 판) launch의 PID 파일. 토큰은 스튜디오와 같은 자리(JANGSEUNG_LOCAL_TOKEN_FILE).
 * 토큰을 실은 요청이 다른 프로그램에 가지 않게, 포트를 짐작하지 않고 상태 확인(토큰 없이 된다)의 표지를 먼저 본다.
 * 표지는 흉내 낼 수 있으므로, launch가 띄운 스튜디오가 살아 있으면 그 토큰을 다른 포트에는 보내지 않는다
 */
export async function findStudio(env: Record<string, string | undefined>, options: { port?: number }): Promise<StudioConnection | { error: string }> {
  const launched = await launchedStudio(env);
  const port = options.port ?? launched?.port;
  const configured = readEnv(env, 'JANGSEUNG_LOCAL_TOKEN_FILE')?.trim();
  const token = (await readFile(configured || path.join(launchDir(env), 'local-token'), 'utf8').catch(() => '')).trim();
  if (!token) return { error: '스튜디오의 로컬 토큰이 없습니다. 먼저 `jangseung launch`로 스튜디오를 띄우세요' };
  const socket = studioSocketPath(path.join(launchDir(env), 'run'));
  if (options.port === undefined && (await answers(socket))) return { origin: port ? studioOrigin(port) : '', socket, token };
  if (port === undefined) return { error: STUDIO_OFF };
  if (!configured && launched?.pid !== undefined && launched.port !== port && isAlive(launched.pid)) {
    return { error: `떠 있는 스튜디오는 ${launched.port === 0 ? '포트를 열지 않았습니다' : `포트 ${launched.port}입니다`}. 그 로컬 토큰을 포트 ${port}에 보내지 않았습니다. --port를 빼고 다시 실행하세요` };
  }
  const origin = studioOrigin(port);
  const health = await probe(`${origin}${HEALTH_PATH}`);
  if (options.port === undefined && !isBStudioHealth(health.body)) {
    // HTTP로 답하지 않는 프로그램일 수도 있어 포트가 쓰이는지 따로 본다
    return { error: health.reachable || (await portInUse(port)) ? `스튜디오가 꺼져 있습니다. 그 포트(${port})는 다른 프로그램이 쓰고 있습니다. 켭니다: jangseung` : STUDIO_OFF };
  }
  if (!health.reachable) return { error: `스튜디오(${origin})에 닿지 못했습니다. \`jangseung launch\`로 띄운 뒤 다시 실행하세요. 다른 포트면 --port를 주세요` };
  if (!isBStudioHealth(health.body)) return { error: `포트 ${port}에서 답하는 프로그램은 스튜디오가 아닙니다. 로컬 토큰을 보내지 않았습니다. \`jangseung launch --port <다른 포트>\`로 띄우세요` };
  return { origin, token };
}

/** 이 소켓에서 듣는 서버가 있는가. 토큰은 싣지 않는다 */
async function answers(socket: string): Promise<boolean> {
  if (!isOwnSocket(socket)) return false;
  try {
    const response = await socketFetch(socket, '/api/health', { signal: AbortSignal.timeout(5_000) });
    await response.body?.cancel();
    return true;
  } catch {
    return false;
  }
}

/** SSE 조각을 이어 붙여 `data:` 값만 꺼낸다. 주석 줄(`: ping`)은 버린다. rest는 다음 조각과 이을 남은 글이다 */
/** 목록 통로가 흘리는 한 조각(#923, 스튜디오의 agents-stream과 같은 모양) */
export type AgentsStreamMessage =
  | { type: 'full'; items: DeskItem[] }
  | { type: 'delta'; items: DeskItem[]; removed: string[]; order: string[] };

/**
 * 서버가 준 JSON의 글 값(키 포함)마다 터미널 제어 순서와 제어 글자를 지운다(줄바꿈은 남는다).
 * desk는 이 글을 터미널에 그대로 그리므로, AI가 만든 글(마지막 답·활동·오류 사유)에 든 OSC 52(클립보드 쓰기)·화면 지우기 같은 순서가
 * 보는 사람의 터미널로 나가지 않게 받는 자리에서 한 번에 지운다. 터미널 바이트(`data`)는 이 함수를 지나지 않는다
 */
export function cleanServerJson(value: unknown): unknown {
  if (typeof value === 'string') return cleanText(value);
  if (Array.isArray(value)) return value.map(cleanServerJson);
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, entry]) => [cleanText(key), cleanServerJson(entry)]));
  return value;
}

/** 지금 목록에 조각을 합친다. 전체를 아직 받지 못했는데 조각이 오면 없다 */
export function applyAgentsMessage(items: readonly DeskItem[] | undefined, message: AgentsStreamMessage): DeskItem[] | undefined {
  if (message.type === 'full') return [...message.items];
  if (!items) return undefined;
  const byId = new Map(items.map((entry) => [entry.id, entry]));
  for (const entry of message.items) byId.set(entry.id, entry);
  for (const id of message.removed) byId.delete(id);
  return message.order.flatMap((id) => {
    const entry = byId.get(id);
    return entry ? [entry] : [];
  });
}

export function parseSse(rest: string, chunk: string): { events: string[]; rest: string } {
  let buffer = rest + chunk;
  const events: string[] = [];
  let end: number;
  while ((end = buffer.indexOf('\n\n')) >= 0) {
    const block = buffer.slice(0, end);
    buffer = buffer.slice(end + 2);
    const data = block
      .split('\n')
      .filter((line) => line.startsWith('data:'))
      .map((line) => line.slice(5).replace(/^ /, ''))
      .join('\n');
    if (data) events.push(data);
  }
  return { events, rest: buffer };
}

export interface StartInput {
  projectId: string;
  request: string;
  /** 'rules'면 규칙대로, 아니면 그 백엔드로 직접. `백엔드@계정id`면 그 계정으로(#885) */
  choice: string;
  /** 직접 고른 AI에서 쓸 모델. 규칙으로 고를 때는 보내지 않는다(스튜디오가 거절한다) */
  model?: string;
  /** 이 요청의 검증에서 확인 선언(studio.yaml의 tests·pageChecks …)의 변경을 받아들인다(#916, ADR-164). 켰을 때만 싣는다 */
  allowCheckChanges?: boolean;
}

/** 고른 것을 백엔드와 계정 id로 나눈다. 계정이 없으면 그 CLI의 기본 계정이다 */
export function splitChoice(choice: string): { backend: string; accountId?: string } {
  const at = choice.indexOf('@');
  return at < 0 ? { backend: choice } : { backend: choice.slice(0, at), accountId: choice.slice(at + 1) };
}

function sessionPath(id: string): string {
  return `/api/sessions/${encodeURIComponent(id)}`;
}

/** 붙은 곳: 포트를 열었으면 그 주소, 아니면 소켓의 자리 */
export function studioAddress({ origin, socket }: StudioConnection): string {
  return origin || `unix:${socket ?? ''}`;
}

export class StudioClient {
  readonly #connection: StudioConnection;
  /** 세션마다 입력을 차례대로 보낸다(앞 입력이 끝나기 전에 뒤 입력이 먼저 닿지 않게) */
  readonly #inputQueue = new Map<string, Promise<void>>();

  constructor(connection: StudioConnection) {
    // 요청 헤더에 싣는 값이라 이상한 값(줄바꿈·`;` 등)은 쓰지 않고 멈춘다
    if (connection.cookie !== undefined && !isSessionCookiePair(connection.cookie)) throw new Error('세션 쿠키 값이 올바르지 않아 쓰지 않습니다');
    this.#connection = connection;
  }

  /**
   * 요청을 보낸다. 로그인한 서버(쿠키가 있는 연결)에는 리다이렉트를 따라가지 않는다 — 쿠키가 서버가 가리킨 다른 곳으로 가면 안 된다.
   * 그 서버가 3xx로 답하면 오류이고, 401이면 로그인이 끝난 것이다. 이 컴퓨터의 로컬 토큰 연결은 예전 그대로다
   */
  async #fetch(pathname: string, init: SocketRequest): Promise<Response> {
    if (this.#connection.socket !== undefined) return socketFetch(this.#connection.socket, pathname, init);
    const remote = this.#connection.cookie !== undefined;
    const response = await fetch(`${this.#connection.origin}${pathname}`, { ...init, ...(remote ? { redirect: 'manual' as const } : {}) });
    if (!remote) return response;
    if (response.status >= 300 && response.status < 400) {
      await response.body?.cancel().catch(() => {});
      throw new StudioRequestError(`서버가 요청을 다른 주소로 보내려 해서(${response.status}) 따르지 않았습니다`, response.status);
    }
    if (response.status === 401) {
      await response.body?.cancel().catch(() => {});
      this.#connection.onUnauthorized?.();
      throw new StudioRequestError('로그인이 끝났습니다. jangseung desk를 다시 실행해 로그인하세요', 401);
    }
    return response;
  }

  get origin(): string {
    return this.#connection.origin;
  }

  /** 붙은 곳을 사람에게 보일 때 쓴다 */
  get address(): string {
    return studioAddress(this.#connection);
  }

  /** 요청에 싣는 쿠키. 로그인한 세션 쿠키가 있으면 그것, 없으면 이 컴퓨터의 로컬 토큰이다 */
  get #cookie(): string {
    return this.#connection.cookie ?? `${LOCAL_TOKEN_COOKIE}=${this.#connection.token}`;
  }

  async #request<T>(method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE', pathname: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    const response = await this.#fetch(pathname, {
      method,
      headers: { cookie: this.#cookie, ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      ...(signal ? { signal } : {}),
    });
    const text = await response.text();
    let parsed: unknown;
    try {
      parsed = cleanServerJson(text ? JSON.parse(text) : {});
    } catch {
      parsed = {};
    }
    if (!response.ok) {
      const message = (parsed as { error?: unknown }).error;
      throw new StudioRequestError(typeof message === 'string' ? message : `스튜디오가 ${response.status}로 답했습니다 (${pathname})`, response.status);
    }
    return parsed as T;
  }

  /** 휴대폰 연결의 상태(켜짐, 귀가 열린 주소, 짝 맺은 기기) */
  phone(): Promise<DeskPhoneView> {
    return this.#request('GET', '/api/phone');
  }

  /** 짝짓기 스위치. 켜면 사설 네트워크 주소에 귀를 열고, 끄면 닫는다 */
  setPhoneEnabled(enabled: boolean): Promise<DeskPhoneView> {
    return this.#request('POST', '/api/phone', { enabled });
  }

  /** 새 짝 코드와 QR에 담을 내용 */
  phonePairing(): Promise<DeskPhonePairing> {
    return this.#request('POST', '/api/phone/pairing');
  }

  async cancelPhonePairing(): Promise<void> {
    await this.#request('DELETE', '/api/phone/pairing');
  }

  async revokePhone(id: string): Promise<void> {
    await this.#request('DELETE', `/api/phone/devices/${encodeURIComponent(id)}`);
  }

  agents(): Promise<DeskOverview> {
    return this.#request('GET', '/api/agents');
  }

  /** 스튜디오가 실험 기능을 켜고 떴는가(/api/health의 experimental, ADR-200). 그 값이 없는 옛 스튜디오면 모른다(undefined) */
  async serverExperimental(): Promise<boolean | undefined> {
    const health = await this.#request<{ experimental?: unknown }>('GET', '/api/health');
    return typeof health.experimental === 'boolean' ? health.experimental : undefined;
  }

  projects(): Promise<DeskProject[]> {
    return this.#request('GET', '/api/projects');
  }

  /** AI 계정 목록(#885). 개인 PC 모드가 아니거나 옛 스튜디오면 실패한다 — 부르는 쪽이 계정 없이 고른다 */
  async accounts(): Promise<DeskAccount[]> {
    return (await this.#request<{ accounts: DeskAccount[] }>('GET', '/api/ai-accounts')).accounts;
  }

  /** 계정마다의 사용량 한도(#889). refresh면 다시 읽기를 청한다(스튜디오가 계정마다 최소 간격을 지킨다) */
  limits(refresh = false): Promise<{ accounts: DeskAccountLimits[]; warning?: string }> {
    return this.#request('GET', `/api/usage/limits${refresh ? '?refresh=1' : ''}`);
  }

  /** 오늘과 최근 7일 CLI·모델별로 쓴 토큰과 비용(#925) */
  spend(): Promise<DeskSpend> {
    return this.#request('GET', '/api/usage/spend');
  }

  rules(): Promise<DeskRulesView> {
    return this.#request('GET', '/api/routing/rules');
  }

  /** 규칙 전체를 바꾼다(#890). 서버가 검사하고, 틀리면 몇 번째 규칙인지 적은 400으로 답한다 */
  async saveRules(rules: DeskRules): Promise<DeskRules> {
    return (await this.#request<{ rules: DeskRules }>('PUT', '/api/routing/rules', rules)).rules;
  }

  /** 계정을 더한다(#890). 설정 폴더는 만들지 않는다(로그인할 때 CLI가 만든다) */
  async addAccount(input: { name: string; backend: string; configDir: string }): Promise<DeskAccount> {
    return (await this.#request<{ account: DeskAccount }>('POST', '/api/ai-accounts', input)).account;
  }

  /** 이름·그림을 고친다. 빈 그림('')은 그림을 지운다(세션마다 무작위) */
  async updateAccount(id: string, patch: { name?: string; sprite?: string }): Promise<DeskAccount> {
    return (await this.#request<{ account: DeskAccount }>('PATCH', `/api/ai-accounts/${encodeURIComponent(id)}`, patch)).account;
  }

  /** 목록에서만 뺀다. 설정 폴더는 그대로다 */
  async removeAccount(id: string): Promise<void> {
    await this.#request('DELETE', `/api/ai-accounts/${encodeURIComponent(id)}`);
  }

  async accountStatus(id: string): Promise<DeskAccountStatus> {
    return (await this.#request<{ status: DeskAccountStatus }>('GET', `/api/ai-accounts/${encodeURIComponent(id)}/status`)).status;
  }

  startLogin(id: string): Promise<DeskLoginStart> {
    return this.#request('POST', `/api/ai-accounts/${encodeURIComponent(id)}/login`);
  }

  async loginProgress(id: string): Promise<DeskLoginProgress> {
    return (await this.#request<{ progress: DeskLoginProgress }>('GET', `/api/ai-accounts/${encodeURIComponent(id)}/login`)).progress;
  }

  async cancelLogin(id: string): Promise<DeskLoginProgress> {
    return (await this.#request<{ progress: DeskLoginProgress }>('DELETE', `/api/ai-accounts/${encodeURIComponent(id)}/login`)).progress;
  }

  /** 여러 AI 비교 목록(#892). 최근 것부터 30개 */
  fleets(): Promise<DeskFleet[]> {
    return this.#request('GET', '/api/fleets');
  }

  fleet(id: string): Promise<DeskFleet> {
    return this.#request('GET', `/api/fleets/${encodeURIComponent(id)}`);
  }

  /** 같은 요청을 여러 AI에 보낸다. 참가자는 2~4이고, 스튜디오가 CLI 로그인을 먼저 확인한다(실패하면 비교를 만들지 않는다) */
  createFleet(input: { projectId: string; request: string; candidates: DeskFleetCandidate[] }): Promise<DeskFleet> {
    // desk가 붙는 스튜디오는 이 컴퓨터 방식이라 참가자는 세션 터미널에서 돈다(새 요청의 terminal: true와 같다)
    return this.#request('POST', '/api/fleets', { ...input, runner: 'terminal' });
  }

  /** 승자를 고른다. 검증을 통과한 참가자만 된다 */
  chooseFleetWinner(id: string, sessionId: string): Promise<DeskFleet> {
    return this.#request('POST', `/api/fleets/${encodeURIComponent(id)}/winner`, { sessionId });
  }

  /** 비교를 지운다. 참가자 세션도 함께 지운다(진행 중인 참가자가 있으면 스튜디오가 409로 막는다) */
  async deleteFleet(id: string): Promise<void> {
    await this.#request('POST', `/api/fleets/${encodeURIComponent(id)}/delete`);
  }

  preview(request: string): Promise<DeskPreview> {
    return this.#request('POST', '/api/routing/preview', { request, intent: 'build' });
  }

  // ─── 작업 나누기(#893, /api/task-plans) ───

  plans(): Promise<DeskPlan[]> {
    return this.#request('GET', '/api/task-plans');
  }

  plan(id: string): Promise<DeskPlan> {
    return this.#request('GET', `/api/task-plans/${encodeURIComponent(id)}`);
  }

  /** 요청으로 새 계획을 만든다. 스튜디오가 레인으로 나누는 동안 계획은 planning이고, 다 나누면 승인 대기다 */
  createPlan(projectId: string, request: string): Promise<DeskPlan> {
    // 레인은 세션 터미널에서 돈다(새 요청의 terminal: true와 같다)
    return this.#request('POST', '/api/task-plans', { projectId, request, runner: 'terminal' });
  }

  /**
   * 프로젝트 폴더의 명세 파일로 계획을 만든다. 경로만 보내고 읽기와 검사는 스튜디오가 한다(문제는 400의 글에 줄마다 온다).
   * start면 승인까지 마친 것으로 보고 곧바로 시작한다. 아니면 승인 대기다
   */
  createFilePlan(projectId: string, planFile: string, start: boolean): Promise<DeskPlan> {
    return this.#request('POST', '/api/task-plans', { projectId, planFile, start, runner: 'terminal' });
  }

  /** 시작하기 전에 사람을 기다리는 명세 파일의 작업을 시작하게 하거나 거절한다 */
  answerPlanTask(id: string, taskId: string, approve: boolean, reason?: string): Promise<DeskPlan> {
    return this.#request('POST', `/api/task-plans/${encodeURIComponent(id)}/tasks/${encodeURIComponent(taskId)}/approval`, { approve, ...(reason === undefined ? {} : { reason }) });
  }

  approvePlan(id: string, publishIssues: boolean): Promise<DeskPlan> {
    return this.#request('POST', `/api/task-plans/${encodeURIComponent(id)}/approval`, { approve: true, publishIssues });
  }

  rejectPlan(id: string): Promise<DeskPlan> {
    return this.#request('POST', `/api/task-plans/${encodeURIComponent(id)}/approval`, { approve: false });
  }

  async deletePlan(id: string): Promise<void> {
    await this.#request('POST', `/api/task-plans/${encodeURIComponent(id)}/delete`);
  }

  /** 멈춘 계획을 이어서 한다. 명세 파일의 계획은 확인되지 않은 작업부터, 그 밖의 계획은 재시작으로 멈춘 통합만 다시 한다 */
  resumePlan(id: string): Promise<DeskPlan> {
    return this.#request('POST', `/api/task-plans/${encodeURIComponent(id)}/resume`);
  }

  /** 레인에 고를 수 있는 AI(이 스튜디오가 허용한 것) */
  async laneBackends(): Promise<string[]> {
    return (await this.#request<{ backends: string[] }>('GET', '/api/task-plans/lane-backends')).backends;
  }

  /**
   * 승인 대기 중인 레인의 AI·계정을 바꾼다. 빈 AI는 "세션과 같음"(계획 기본)이다.
   * 계정은 늘 함께 보낸다: 빈 계정은 그 CLI의 기본 계정이라, 같은 AI의 다른 계정에서 기본 계정으로 돌아갈 때도 지운다
   */
  async setLane(id: string, laneId: string, backend: string, accountId?: string): Promise<DeskPlan> {
    const route = `/api/task-plans/${encodeURIComponent(id)}/lanes/${encodeURIComponent(laneId)}/backend`;
    return (await this.#request<{ plan: DeskPlan }>('POST', route, { backend, accountId: accountId ?? '' })).plan;
  }

  /** 새 요청을 터미널로 보낸다(#836): 규칙(또는 직접 고른 AI)으로 세션을 만들고 터미널을 열어 첫 요청을 CLI에 넣는다 */
  start(input: StartInput): Promise<DeskStartResult> {
    const picked = splitChoice(input.choice);
    const route = input.choice === 'rules' ? { route: 'rules' } : { route: 'direct', backend: picked.backend, ...(picked.accountId ? { accountId: picked.accountId } : {}), ...(input.model ? { model: input.model } : {}) };
    return this.#request('POST', '/api/sessions', {
      projectId: input.projectId,
      ...route,
      request: input.request,
      intent: 'build',
      terminal: true,
      ...(input.allowCheckChanges ? { allowCheckChanges: true } : {}),
    });
  }

  /** 첫 요청 없이 세션만 만든다(셸 칸에서 claude를 쳤을 때). 작업 복사본에서 일하고 샌드박스는 첫 요청 때 켜진다 */
  createSession(projectId: string, backend: string): Promise<{ id: string }> {
    return this.#request('POST', '/api/sessions', { projectId, backend, workspace: 'copy' });
  }

  /** 세션을 멈춘다(샌드박스·터미널을 내린다. 기록과 작업 복사본은 남는다) */
  async stop(id: string): Promise<void> {
    await this.#request('DELETE', `/api/sessions/${encodeURIComponent(id)}`);
  }

  /** 멈춘 세션을 같은 작업 복사본으로 다시 띄운다. 켜지는 것은 기다리지 않는다 */
  async resume(id: string): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/resume`);
  }

  // ─── 요구사항·문서(#894). 웹 세션 화면의 요구사항 묶음(명세·테스트·문서·현황)이 쓰는 API 그대로 ───

  requirements(id: string): Promise<DeskRequirements> {
    return this.#request('GET', `/api/sessions/${encodeURIComponent(id)}/requirements`);
  }

  tests(id: string): Promise<DeskTests> {
    return this.#request('GET', `/api/sessions/${encodeURIComponent(id)}/tests`);
  }

  async docs(id: string): Promise<DeskDocEntry[]> {
    return (await this.#request<{ docs: DeskDocEntry[] }>('GET', `/api/sessions/${encodeURIComponent(id)}/docs`)).docs;
  }

  /** 문서 하나. docs/ 아래 마크다운과 README.md·CHANGELOG.md·CONTRIBUTING.md만 된다(스튜디오가 거른다) */
  async doc(id: string, file: string): Promise<string> {
    return (await this.#request<{ content: string }>('GET', `/api/sessions/${encodeURIComponent(id)}/docs/content?${new URLSearchParams({ path: file })}`)).content;
  }

  /** 문서를 작업 복사본에 쓴다(다음 체크포인트·PR에 실린다). 요청을 처리하는 동안 요구사항 문서는 스튜디오가 받지 않는다 */
  async saveDoc(id: string, file: string, content: string): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/docs/content`, { path: file, content });
  }

  projectStatus(id: string): Promise<DeskProjectStatus> {
    return this.#request('GET', `/api/sessions/${encodeURIComponent(id)}/status`);
  }

  /** 사람이 확인했다고 남긴다(무엇을 어떻게 확인했는지 note에 적는다) */
  verifyRequirement(id: string, requirementId: string, note: string): Promise<DeskRequirements> {
    return this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/requirements/verify`, { requirementId, note });
  }

  clearVerification(id: string, requirementId: string): Promise<DeskRequirements> {
    return this.#request('DELETE', `/api/sessions/${encodeURIComponent(id)}/requirements/verify`, { requirementId });
  }

  /** 추출 결과를 docs/requirements.md로 저장한다(웹의 "docs/requirements.md로 저장") */
  applyRequirements(id: string, draft: Pick<DeskRequirementsDraft, 'requirements' | 'assumptions' | 'manualSteps'>): Promise<DeskRequirements> {
    return this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/requirements/apply`, { requirements: draft.requirements, assumptions: draft.assumptions ?? [], manualSteps: draft.manualSteps ?? [] });
  }

  /** AI별 결과표(#891). 서버가 계정별 묶음과 최근 실패를 함께 준다(옛 서버는 주지 않는다). from을 주면 그 시각부터(옛 서버는 무시한다) */
  routingStats(from?: string): Promise<RecordsStats> {
    return this.#request('GET', `/api/routing/stats${from ? `?${new URLSearchParams({ from })}` : ''}`);
  }

  /** 프로젝트 토큰 보고서(#891). from을 주면 그 시각부터 */
  async tokenReport(projectId: string, from?: string): Promise<RecordsReport> {
    const query = from ? `?${new URLSearchParams({ from })}` : '';
    return (await this.#request<{ report: RecordsReport }>('GET', `/api/projects/${encodeURIComponent(projectId)}/token-report${query}`)).report;
  }

  /** 세션 스냅숏(체크포인트, 다시 검증 기록, AI 리뷰, 저장소) */
  session(id: string): Promise<DetailSnapshot> {
    return this.#request('GET', sessionPath(id));
  }

  /** 체크포인트 하나의 diff(시크릿 값은 서버가 가린다) */
  async checkpointPatch(id: string, sha: string): Promise<string> {
    return (await this.#request<{ patch: string }>('GET', `${sessionPath(id)}/checkpoints/${encodeURIComponent(sha)}`)).patch;
  }

  /** 체크포인트 하나가 무엇을 확인하고 남았는지(#1983). 옛 스튜디오는 이 경로가 없어 404로 답한다 */
  checkpointEvidence(id: string, sha: string): Promise<CheckpointEvidenceView> {
    return this.#request('GET', `${sessionPath(id)}/checkpoints/${encodeURIComponent(sha)}/evidence`);
  }

  /** 마지막 체크포인트 뒤의 지금 변경(#924). 시크릿 값과 비밀 파일은 서버가 가리고 뺀다 */
  liveChanges(id: string): Promise<LiveChangesView> {
    return this.#request('GET', `${sessionPath(id)}/changes`);
  }

  /**
   * 에이전트별 최근 활동 기록(#1411). 메인과 서브에이전트마다 도구 호출과 코드 조각을 준다. 비밀 값과 비밀 파일은 서버가 가리고 뺀다.
   * 옛 스튜디오는 이 경로가 없어 404로 답한다(부르는 쪽이 화면에 까닭을 적는다)
   */
  agentActivity(id: string): Promise<ActivityLogView> {
    return this.#request('GET', `${sessionPath(id)}/agents/activity`);
  }

  /** 체크포인트로 되돌린다. 시작만 하고 돌아온다(진행은 세션 이벤트로 온다) */
  async restoreCheckpoint(id: string, sha: string): Promise<void> {
    await this.#request('POST', `${sessionPath(id)}/checkpoints/${encodeURIComponent(sha)}/restore`);
  }

  /** 지금 체크포인트를 같은 게이트로 다시 검증한다(에이전트는 돌리지 않는다) */
  async reverify(id: string, sha: string): Promise<void> {
    await this.#request('POST', `${sessionPath(id)}/checkpoints/${encodeURIComponent(sha)}/reverify`);
  }

  /** 세션 기록을 지운다. 멈춘 세션만 된다(서버가 409로 막는다) */
  async deleteSession(id: string): Promise<void> {
    await this.#request('POST', `${sessionPath(id)}/delete`);
  }

  /** 올리기 전 점검. 아무것도 올리지 않는다 */
  exportPreview(id: string): Promise<DetailExportPreview> {
    return this.#request('POST', `${sessionPath(id)}/export/preview`, {});
  }

  /** 브랜치를 올리고, pullRequest면 PR도 만든다 */
  exportSession(id: string, pullRequest: boolean): Promise<DetailExportResult> {
    return this.#request('POST', `${sessionPath(id)}/export`, { pullRequest });
  }

  /** AI 리뷰 라운드를 (다시) 돌린다. 시작만 하고 돌아온다 */
  async reviewRound(id: string, restart: boolean): Promise<void> {
    await this.#request('POST', `${sessionPath(id)}/review`, { restart });
  }

  /** AI 리뷰의 지적 하나를 오탐으로 닫는다 */
  async resolveFinding(id: string, input: { round: number; findingIndex: number; reason: string }): Promise<void> {
    await this.#request('POST', `${sessionPath(id)}/review/resolve`, input);
  }

  /** 세션 이름을 바꾼다. 빈 이름은 이름을 지운다(#864) */
  async rename(id: string, label: string): Promise<void> {
    await this.#request('PATCH', `/api/sessions/${encodeURIComponent(id)}`, { label });
  }

  async open(id: string, cols: number, rows: number): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/terminal`, { action: 'open', cols, rows });
  }

  async resize(id: string, cols: number, rows: number): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/terminal`, { action: 'resize', cols, rows });
  }

  input(id: string, data: string): Promise<void> {
    const previous = this.#inputQueue.get(id) ?? Promise.resolve();
    const next = previous
      .catch(() => {})
      .then(async () => {
        for (let at = 0; at < data.length; ) {
          let end = Math.min(data.length, at + INPUT_CHUNK);
          // 서로게이트 쌍(이모지 등) 한가운데서 나누지 않는다
          if (end < data.length && /[\ud800-\udbff]/.test(data[end - 1]!)) end -= 1;
          await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/terminal`, { action: 'input', data: data.slice(at, end) });
          at = end;
        }
      });
    this.#inputQueue.set(id, next);
    return next;
  }

  /**
   * CLI 시작 창(폴더 신뢰 등)에 키 묶음을 보낸다(#1873). 시작 창인지와 앞 프로세스가 CLI인지는 스튜디오가 키마다 확인하고, 모르면 409로 거절한다.
   * 이 길이 없는 스튜디오(옛 판, 다른 엔진)는 404·501로 답한다
   */
  async startKeys(id: string, keys: readonly string[]): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/terminal/start-keys`, { keys });
  }

  /**
   * 에이전트 목록 통로(#923). 처음에 전체를, 그 뒤로 바뀐 조각을 받아 합친 전체 목록을 onUpdate로 넘긴다.
   * signal로 끊으면 끝난다. 서버가 끊어도 끝난다. 옛 스튜디오(경로 없음)는 상태 404로 실패한다
   */
  async agentsStream(onUpdate: (overview: DeskOverview) => void, signal: AbortSignal): Promise<void> {
    let response: Response;
    try {
      response = await this.#fetch('/api/agents/stream', {
        headers: { cookie: this.#cookie, accept: 'text/event-stream' },
        signal,
      });
    } catch (error) {
      if (signal.aborted) return;
      throw error;
    }
    if (!response.ok || !response.body) {
      const body = cleanServerJson(await response.json().catch(() => ({}))) as { error?: string };
      throw new StudioRequestError(body.error ?? `목록 통로를 열지 못했습니다 (${response.status})`, response.status);
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let rest = '';
    let items: DeskItem[] | undefined;
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) return;
        const parsed = parseSse(rest, decoder.decode(value, { stream: true }));
        rest = parsed.rest;
        for (const data of parsed.events) {
          let message: AgentsStreamMessage;
          try {
            message = cleanServerJson(JSON.parse(data)) as AgentsStreamMessage;
          } catch {
            continue;
          }
          const next = applyAgentsMessage(items, message);
          // 전체를 받기 전의 조각은 합칠 바탕이 없으므로 버린다
          if (!next) continue;
          items = next;
          onUpdate({ items });
          if (signal.aborted) return;
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      throw error;
    } finally {
      reader.cancel().catch(() => {});
    }
  }

  /** 칸들의 터미널 출력을 묶음 통로 하나로 받는다(ADR-177). signal로 끊으면 끝난다. 서버가 끊어도 끝난다 */
  async stream(ids: readonly string[], onMessage: (id: string, message: DeskTerminalMessage) => void, signal: AbortSignal): Promise<void> {
    let response: Response;
    try {
      response = await this.#fetch(`/api/terminals/stream?${new URLSearchParams({ ids: ids.join(',') })}`, {
        headers: { cookie: this.#cookie, accept: 'text/event-stream' },
        signal,
      });
    } catch (error) {
      if (signal.aborted) return;
      throw error;
    }
    if (!response.ok || !response.body) {
      const body = cleanServerJson(await response.json().catch(() => ({}))) as { error?: string };
      throw new Error(body.error ?? `터미널 통로를 열지 못했습니다 (${response.status})`);
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let rest = '';
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) return;
        const parsed = parseSse(rest, decoder.decode(value, { stream: true }));
        rest = parsed.rest;
        for (const event of parsed.events) {
          try {
            const { id, message } = JSON.parse(event) as { id: string; message: DeskTerminalMessage };
            // data는 CLI가 낸 터미널 바이트라 그대로 칸에 그린다. 그 밖의 메시지(상태·경고 글)는 desk가 그리므로 정리한다
            onMessage(id, message.kind === 'data' ? message : (cleanServerJson(message) as DeskTerminalMessage));
          } catch {
            // 깨진 조각은 버린다
          }
          if (signal.aborted) return;
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      throw error;
    } finally {
      reader.cancel().catch(() => {});
    }
  }

  // ─── 실행·미리보기·저장소 화면(#895) ───

  /** 세션 이벤트를 받는다. 처음에 스냅샷과 지금까지의 기록이 오고, 그 뒤로 새 이벤트가 온다. signal로 끊으면 끝난다 */
  async sessionEvents(id: string, onEvent: (event: DeskSessionEvent) => void, signal: AbortSignal): Promise<void> {
    let response: Response;
    try {
      response = await this.#fetch(`/api/sessions/${encodeURIComponent(id)}/events`, {
        headers: { cookie: this.#cookie, accept: 'text/event-stream' },
        signal,
      });
    } catch (error) {
      if (signal.aborted) return;
      throw error;
    }
    if (!response.ok || !response.body) {
      const body = cleanServerJson(await response.json().catch(() => ({}))) as { error?: string };
      throw new StudioRequestError(body.error ?? `세션 이벤트를 받지 못했습니다 (${response.status})`, response.status);
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let rest = '';
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) return;
        const parsed = parseSse(rest, decoder.decode(value, { stream: true }));
        rest = parsed.rest;
        for (const data of parsed.events) {
          try {
            onEvent(cleanServerJson(JSON.parse(data)) as DeskSessionEvent);
          } catch {
            // 깨진 조각은 버린다
          }
          if (signal.aborted) return;
        }
      }
    } catch (error) {
      if (signal.aborted) return;
      throw error;
    } finally {
      reader.cancel().catch(() => {});
    }
  }

  /** 서비스를 켜거나 끈다(서비스 선택). 상태는 세션 이벤트(service)로 온다 */
  async setService(id: string, service: string, on: boolean): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/services/${encodeURIComponent(service)}/selection`, { on });
  }

  /** 잠든 세션의 샌드박스를 지금 켠다 */
  async boot(id: string): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/boot`);
  }

  /**
   * 브라우저로 열 미리보기 주소. 원격 미리보기 게이트웨이가 있으면 스튜디오가 주는 1회용 주소를, 아니면 이 컴퓨터의 로컬 프록시 주소를
   * 받는다(웹 화면과 같은 길). 로컬 프록시를 받지 못하면 서비스 주소를 그대로 쓴다
   */
  async previewUrl(id: string, service: Pick<DeskService, 'name' | 'url' | 'previewUrl'>): Promise<string> {
    const session = encodeURIComponent(id);
    if (service.previewUrl) {
      return (await this.#request<{ url: string }>('POST', `/api/sessions/${session}/preview-access`, { service: service.name, path: '/' })).url;
    }
    try {
      const { url } = await this.#request<{ url?: string }>('POST', `/api/sessions/${session}/services/${encodeURIComponent(service.name)}/preview-proxy`);
      if (url) return url;
    } catch (error) {
      if (!service.url) throw error;
    }
    if (!service.url) throw new Error(`${service.name}의 주소가 아직 없습니다`);
    return service.url;
  }

  submission(id: string): Promise<DeskSubmission> {
    return this.#request('GET', `/api/sessions/${encodeURIComponent(id)}/submission`);
  }

  repository(projectId: string, kind: 'issues' | 'pulls', state: 'open' | 'closed'): Promise<DeskRepoList> {
    return this.#request('GET', `/api/projects/${encodeURIComponent(projectId)}/repository/${kind}?state=${state}`);
  }

  // ─── 폴더 열기(#916): 웹의 폴더 선택 모달과 폴더 열기 미리보기가 쓰던 API 그대로 ───

  /** 폴더의 하위 폴더. 빈 경로면 홈이다. `~`는 스튜디오가 펼친다 */
  folders(folder: string): Promise<FolderListingView> {
    return this.#request('GET', `/api/folders${folder ? `?${new URLSearchParams({ path: folder })}` : ''}`);
  }

  /** 이 폴더를 열면 무엇을 할지(쓰지 않는다) */
  proposeFolder(folder: string): Promise<FolderProposalView> {
    return this.#request('POST', '/api/projects/open', { path: folder });
  }

  /** 제안한 파일을 쓰고 프로젝트로 등록한다. 같은 폴더면 있던 id를 돌려준다. workspace는 코드·테스트만 등록(#946)의 테스트 명령 */
  registerFolder(folder: string, workspace?: { test: readonly string[] }): Promise<{ id: string; created: boolean; written: string[]; excluded: boolean }> {
    return this.#request('POST', '/api/projects/open', { path: folder, apply: true, ...(workspace ? { workspace } : {}) });
  }

  /** 등록한 프로젝트를 목록에서 뺀다. 폴더 안의 파일과 세션 기록은 남는다 */
  removeProject(id: string): Promise<{ id: string; path: string }> {
    return this.#request('DELETE', `/api/projects/${encodeURIComponent(id)}`);
  }

  /** 등록한 프로젝트를 새 폴더에 다시 잇는다(id 유지) */
  relinkProject(id: string, folder: string, workspace?: { test: readonly string[] }): Promise<{ id: string; path: string; written: string[]; excluded: boolean }> {
    return this.#request('POST', `/api/projects/${encodeURIComponent(id)}/relink`, { path: folder, ...(workspace ? { workspace } : {}) });
  }

  // ─── 탐색형 QA(#916): 웹 화면 탭의 QA가 쓰던 API 그대로. 상태는 GET으로 받는다 ───

  /** 지금 도는(또는 마지막으로 끝난) 실행. 없으면 null */
  exploreQa(id: string): Promise<DeskQaRun | null> {
    return this.#request('GET', `/api/sessions/${encodeURIComponent(id)}/explore-qa`);
  }

  startExploreQa(id: string, input: DeskQaStart): Promise<DeskQaRun> {
    return this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/explore-qa`, { action: 'start', ...input });
  }

  async stopExploreQa(id: string): Promise<void> {
    await this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/explore-qa`, { action: 'stop' });
  }

  /** 끝난 실행의 동작을 studio.yaml의 화면 확인(pageChecks)으로 덧붙인다. 저장할 수 없는 동작은 까닭과 함께 돌려준다 */
  saveExploreQa(id: string, service: string): Promise<{ path: string; skipped: Array<{ index: number; tool: string; reason: string }> }> {
    return this.#request('POST', `/api/sessions/${encodeURIComponent(id)}/explore-qa`, { action: 'save', service });
  }

  /** 산출물(QA 화면 사진 등)을 받는 주소. 포트를 열지 않은 서버면 브라우저로 열 주소가 없다 */
  artifactUrl(id: string, artifact: string): string | undefined {
    if (!this.origin) return undefined;
    const segments = artifact.split('/').filter(Boolean).map(encodeURIComponent);
    return `${this.origin}/api/sessions/${encodeURIComponent(id)}/artifacts/${segments.join('/')}`;
  }

  // ─── 확인 선언 변경 허용(#916, ADR-164): 터미널 세션의 다음 요청 하나에만 ───

  /** 이 세션의 다음 요청 하나에서 확인 선언의 변경을 받아들일지 켜고 끈다. 지금 켜져 있는지 돌려준다 */
  async allowCheckChanges(id: string, allow: boolean): Promise<boolean> {
    return (await this.#request<{ armed: boolean }>('POST', `/api/sessions/${encodeURIComponent(id)}/check-changes`, { allow })).armed;
  }
}
