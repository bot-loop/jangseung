import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { writeSession, type PersistedSession } from '../../lib/server/session-store';
import { createWorld, Driver, readLocalToken, summarizeDocker, type BaselineSnapshot, type Target, type World, type WorldOptions } from './harness';
import { normalizer } from './normalize';

/**
 * 읽기 시나리오(ADR-255, #1515): 저장된 세션 폴더를 먼저 써 놓고 시작한 서버에 읽기 요청만 보내, 목록·스냅샷·이벤트 되감기의 답을 기준 사진으로 고정한다.
 * 세션을 만들지 않는다(그래서 `runScenario`가 아니라 `runReadScenario`다). 같은 시나리오를 Node 서버(기준)와 Rust 엔진(`--engine rust`, Node 없음)에 돌려 같은 사진이 나오는지 견준다.
 *
 * 세션 폴더 고정물은 진짜 TS 코드(`writeSession`)가 쓴다: 저장 형식이 서버가 쓰는 것과 같다(손으로 쓴 글자가 아니다).
 * 사진에는 응답과 이벤트, 세션 폴더의 파일 목록과 "읽기만으로 바뀐 파일", docker 호출이 든다(읽기만 하므로 docker 호출은 없어야 한다).
 */
export interface ReadScenario {
  name: string;
  /** 무엇을 고정하는가 */
  covers: string;
  options?: WorldOptions;
  /** 세션 폴더(`world.sessionsDir`)에 고정물을 쓴다. 서버를 띄우기 전에 한 번 돈다 */
  fixtures: (world: World) => Promise<void>;
  run: (reader: ReadDriver) => Promise<void>;
}

/** 이 프로세스가 아닌, 이미 끝난 프로세스의 pid(주인이 죽은 세션) */
export function deadPid(): number {
  const child = spawnSync(process.execPath, ['-e', '0']);
  if (!child.pid) throw new Error('끝난 프로세스의 pid를 얻지 못했습니다');
  return child.pid;
}

export interface Fixture {
  /** 세션 폴더 이름 */
  dir: string;
  id: string;
  projectId?: string;
  status?: string;
  savedAt: string;
  owner?: string;
  label?: string;
  accountId?: string;
  pid?: number;
  history?: unknown[];
  /** 저장 파일 본문을 고친다(모양이 틀린 파일, 모르는 필드) */
  mutate?: (data: { snapshot: Record<string, unknown> } & Record<string, unknown>) => void;
}

const SHA = '1111111111111111111111111111111111111111';

/** 진짜 세션 저장 코드(`writeSession`)로 세션 폴더 하나를 쓴다 */
export async function writeFixture(world: World, fixture: Fixture, pid: number): Promise<void> {
  const projectId = fixture.projectId ?? 'demo';
  const workDir = path.join(world.sessionsDir, fixture.dir);
  const snapshot: Record<string, unknown> = {
    id: fixture.id,
    projectId,
    projectName: projectId,
    workDir,
    workspace: 'copy',
    status: fixture.status ?? 'stopped',
    mode: 'claude-code',
    backend: 'claude-code',
    owner: fixture.owner ?? 'local',
    running: false,
    ...(fixture.accountId ? { accountId: fixture.accountId } : {}),
    ...(fixture.label ? { label: fixture.label } : {}),
    services: [{ name: 'app', template: 'nextjs', preview: 'browser', hasContract: false, state: 'stopped' }],
    checkpoints: [{ sha: SHA, shortSha: SHA.slice(0, 7), message: '세션 시작 (main 브랜치)', files: ['app/hello.txt'], createdAt: '2026-11-01T00:00:00.000Z' }],
    repository: { kind: 'local', base: 'main', branch: `b-studio/${projectId}-${fixture.id}`, remote: path.join(world.projectsDir, projectId), canCreatePullRequest: false, sourceDirtyFiles: 0 },
    externals: [],
    terminal: true,
    terminalMode: 'host',
  };
  const data = {
    version: 1,
    savedAt: fixture.savedAt,
    owner: { pid: fixture.pid ?? pid },
    snapshot,
    history: fixture.history ?? [],
    demoIndex: 0,
    sourceDirtyFiles: 0,
    sandbox: { id: `studio-${projectId}-abc123`, provider: 'local-docker' },
    git: { branch: `b-studio/${projectId}-${fixture.id}`, lastCheckpoint: SHA },
  } as { snapshot: Record<string, unknown> } & Record<string, unknown>;
  fixture.mutate?.(data);
  await mkdir(workDir, { recursive: true });
  await writeSession(data as unknown as PersistedSession);
}

async function writeFixtures(world: World, fixtures: Fixture[]): Promise<void> {
  const pid = deadPid();
  for (const fixture of fixtures) await writeFixture(world, fixture, pid);
}

const RUN_DONE = [
  { type: 'notice', at: '2026-11-01T00:00:01.000Z', text: '세션을 시작했습니다' },
  { type: 'run_started', runId: 'run-1', request: '버튼을 만들어 주세요', at: '2026-11-01T00:00:02.000Z', backend: 'claude-code', by: 'local', via: 'terminal' },
  { type: 'run_finished', runId: 'run-1', status: 'done', summary: '버튼을 만들었습니다.', model: 'fake-model' },
];

/** 끝나지 못한 요청이 든 기록: 읽을 때 서버가 "끝내지 못했습니다"로 닫아 보여 준다 */
const RUN_OPEN = [
  { type: 'run_started', runId: 'run-9', request: '끝나지 못한 요청', at: '2026-11-02T00:00:02.000Z', backend: 'claude-code', by: 'local', via: 'terminal' },
  { type: 'notice', at: '2026-11-02T00:00:03.000Z', text: '작업 중입니다' },
];

const MANY: Fixture[] = [
  { dir: 'demo-alpha', id: 'alpha', savedAt: '2026-11-01T10:00:00.000Z', history: RUN_DONE },
  { dir: 'demo-bravo', id: 'bravo', savedAt: '2026-11-03T10:00:00.000Z', label: '두 번째 세션', accountId: 'acct-1', owner: 'dev', history: RUN_OPEN },
  { dir: 'demo-charlie', id: 'charlie', savedAt: '2026-11-02T10:00:00.000Z', history: [] },
  { dir: 'other-delta', id: 'delta', projectId: 'other', savedAt: '2026-11-04T10:00:00.000Z', history: RUN_DONE, mutate: (data) => void (data.snapshot.futureField = { 모르는: ['필드', 1] }) },
  { dir: 'other-echo', id: 'echo', projectId: 'other', savedAt: '2026-11-02T10:00:00.000Z', history: [] },
  // 모양이 틀려(services가 배열이 아니다) 건너뛴다. 파일은 그대로 둔다
  { dir: 'zz-broken', id: 'broken', savedAt: '2026-11-09T10:00:00.000Z', mutate: (data) => void (data.snapshot.services = 'none') },
];

export const readScenarios: ReadScenario[] = [
  {
    name: 'read-sessions-list',
    covers: '저장된 세션 목록: 최근 것부터, projectId·limit 필터(Number 규칙), 모양이 틀려 건너뛴 세션과 세션이 아닌 폴더·파일은 없다',
    fixtures: async (world) => {
      await writeFixtures(world, MANY);
      // 세션 파일이 없는 폴더와 평범한 파일은 세션이 아니다
      await mkdir(path.join(world.sessionsDir, 'notes'), { recursive: true });
      await writeFile(path.join(world.sessionsDir, 'README.txt'), '세션이 아닌 파일\n');
    },
    run: async (reader) => {
      await reader.get('전체 목록', '/api/sessions');
      await reader.get('프로젝트로 거르기', '/api/sessions?projectId=demo');
      await reader.get('limit으로 자르기', '/api/sessions?projectId=demo&limit=1');
      await reader.get('소수 limit은 버린다', '/api/sessions?projectId=demo&limit=2.9');
      await reader.get('limit 0은 기본값', '/api/sessions?projectId=other&limit=0');
      await reader.get('limit이 글자면 기본값', '/api/sessions?projectId=demo&limit=abc');
      await reader.get('projectId 없이 limit만', '/api/sessions?limit=1');
      await reader.get('빈 projectId는 거르지 않는다', '/api/sessions?projectId=');
      await reader.get('없는 프로젝트', '/api/sessions?projectId=none');
    },
  },
  {
    name: 'read-session-snapshot',
    covers: '세션 스냅샷 하나: 읽어 온 세션은 멈춘 모습으로(모르는 필드는 그대로), 없는 id와 건너뛴 세션과 주인이 살아 있는 세션은 404',
    fixtures: async (world) => {
      await writeFixtures(world, MANY);
      // 주인이 이 서버가 아닌 살아 있는 프로세스(이 시험)인 세션은 다른 서버가 쓰는 것이라 건드리지 않는다.
      // 주인은 시작한 뒤에 저장하므로 저장 시각이 이 시험 프로세스의 시작보다 뒤다(옛 시각이면 다시 쓰인 pid로 본다, #1921). 404라 사진에 나오지 않는다
      await writeFixture(world, { dir: 'owned', id: 'owned', savedAt: '2999-01-01T00:00:00.000Z', status: 'ready', pid: process.pid }, 0);
    },
    run: async (reader) => {
      await reader.get('끝난 세션', '/api/sessions/alpha');
      await reader.get('끝나지 못한 요청이 든 세션', '/api/sessions/bravo');
      await reader.get('모르는 필드가 든 세션', '/api/sessions/delta');
      await reader.get('없는 id', '/api/sessions/nope');
      await reader.get('모양이 틀려 건너뛴 세션', '/api/sessions/broken');
      await reader.get('주인이 살아 있는 세션', '/api/sessions/owned');
    },
  },
  {
    name: 'read-session-events',
    covers: '이벤트 되감기: snapshot → 기록(끝나지 못한 요청은 닫아서) → snapshot_sync, 헤더, 없는 세션은 404',
    fixtures: async (world) => writeFixtures(world, MANY),
    run: async (reader) => {
      await reader.stream('끝난 세션 되감기', '/api/sessions/alpha/events');
      await reader.stream('끝나지 못한 요청이 든 세션 되감기', '/api/sessions/bravo/events');
      await reader.stream('기록이 없는 세션 되감기', '/api/sessions/charlie/events');
      await reader.stream('없는 세션', '/api/sessions/nope/events');
      await reader.stream('건너뛴 세션', '/api/sessions/broken/events');
    },
  },
  {
    name: 'read-empty-sessions-dir',
    covers: '세션이 하나도 없는 폴더: 빈 목록, 없는 세션은 404, /api/health는 로그인 없이 같은 답',
    fixtures: async () => {},
    run: async (reader) => {
      await reader.get('빈 목록', '/api/sessions');
      await reader.get('없는 세션', '/api/sessions/alpha');
      await reader.stream('없는 세션의 이벤트', '/api/sessions/alpha/events');
      await reader.get('health', '/api/health');
    },
  },
];

/** 읽기 요청을 보내고 응답을 사진에 남긴다. 서버가 어느 엔진이든 같은 방식으로 읽는다 */
export class ReadDriver {
  readonly exchanges: Array<{ step: string; method: string; path: string; status: number; contentType: string | null; body: unknown }> = [];
  readonly streams: Array<{ step: string; path: string; status: number; headers: Record<string, string | null>; frames: unknown[] }> = [];

  constructor(
    readonly origin: string,
    readonly world: World,
  ) {}

  /** 실행마다 달라지는 임시 폴더 경로만 자리표시자로 바꾼다 */
  #scrub(value: unknown): unknown {
    if (typeof value === 'string') return value.replaceAll(this.world.root, '<root>');
    if (Array.isArray(value)) return value.map((item) => this.#scrub(item));
    if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, inner]) => [this.#scrub(key), this.#scrub(inner)]));
    return value;
  }

  /** 인증 없는 서버는 상태 확인 말고는 모든 요청에 로컬 토큰 쿠키를 요구한다(`Driver`와 같은 규칙). 쿠키는 사진에 들어가지 않는다 */
  protected async localTokenHeader(pathname: string): Promise<Record<string, string>> {
    return Driver.needsLocalToken(pathname) ? { cookie: `b_studio_local=${await readLocalToken(this.world)}` } : {};
  }

  /**
   * 메서드·본문·헤더를 정해 보낸다(보관 세션 바꾸기, ADR-257). 본문은 **원문 글자 그대로** 보낸다(깨진 JSON·빈 본문을 보내려는 것이다).
   * 사진에는 보낸 본문 글자(`sent`)와 응답을 남기고 헤더는 남기지 않는다(비밀이 든다). `localToken: false`면 로컬 토큰 쿠키를 싣지 않는다
   */
  async request(step: string, method: string, pathname: string, init: { body?: string; headers?: Record<string, string>; localToken?: boolean } = {}): Promise<void> {
    const token: Record<string, string> = init.localToken === false || !Driver.needsLocalToken(pathname) ? {} : { cookie: `b_studio_local=${await readLocalToken(this.world)}` };
    const response = await fetch(new URL(pathname, this.origin), {
      method,
      headers: { host: 'localhost:3000', ...(init.body === undefined ? {} : { 'content-type': 'application/json' }), ...token, ...init.headers } as Record<string, string>,
      ...(init.body === undefined ? {} : { body: init.body }),
    });
    const text = await response.text();
    let body: unknown = text;
    try {
      body = text === '' ? null : JSON.parse(text);
    } catch {
      // JSON이 아닌 본문은 글 그대로 남긴다
    }
    this.exchanges.push({ step, method, path: pathname, ...(init.body === undefined ? {} : { sent: init.body }), status: response.status, contentType: response.headers.get('content-type'), body: this.#scrub(body) } as (typeof this.exchanges)[number]);
  }

  async get(step: string, pathname: string): Promise<void> {
    const response = await fetch(new URL(pathname, this.origin), { headers: { host: 'localhost:3000', ...(await this.localTokenHeader(pathname)) } });
    const text = await response.text();
    let body: unknown = text;
    try {
      body = text === '' ? null : JSON.parse(text);
    } catch {
      // JSON이 아닌 본문은 글 그대로 남긴다
    }
    this.exchanges.push({ step, method: 'GET', path: pathname, status: response.status, contentType: response.headers.get('content-type'), body: this.#scrub(body) });
  }

  /**
   * SSE를 열어 `snapshot_sync`(되감기의 끝)가 올 때까지 조각을 모으고 닫는다. 연결할 수 없으면(404) 일반 응답으로 남긴다.
   * 사진에는 두 엔진이 같은 값을 내는 헤더만 남긴다: `Connection`은 앞단이 hop-by-hop이라 빼므로 Node 쪽에서는 보이지 않는다
   */
  async stream(step: string, pathname: string): Promise<void> {
    const abort = new AbortController();
    const response = await fetch(new URL(pathname, this.origin), { headers: { host: 'localhost:3000', accept: 'text/event-stream', ...(await this.localTokenHeader(pathname)) }, signal: abort.signal });
    if (!response.ok || !response.body) {
      const text = await response.text();
      this.exchanges.push({ step, method: 'GET', path: pathname, status: response.status, contentType: response.headers.get('content-type'), body: this.#scrub(JSON.parse(text) as unknown) });
      return;
    }
    const frames: unknown[] = [];
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    const deadline = Date.now() + 30_000;
    read: for (;;) {
      if (Date.now() > deadline) throw new Error(`되감기가 끝나지 않았습니다(${pathname}): 지금까지 ${frames.length}조각`);
      const { done, value } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      for (let at = buffer.indexOf('\n\n'); at >= 0; at = buffer.indexOf('\n\n')) {
        const frame = buffer.slice(0, at);
        buffer = buffer.slice(at + 2);
        const line = frame.split('\n').find((candidate) => candidate.startsWith('data: '));
        if (!line) continue;
        const event = JSON.parse(line.slice(6)) as { type?: string };
        frames.push(this.#scrub(event));
        if (event.type === 'snapshot_sync') break read;
      }
    }
    abort.abort();
    const header = (name: string) => response.headers.get(name);
    this.streams.push({ step, path: pathname, status: response.status, headers: { 'content-type': header('content-type'), 'cache-control': header('cache-control'), 'x-accel-buffering': header('x-accel-buffering') }, frames });
  }
}

/** 세션 폴더의 파일을 모두 읽는다(상대 경로 → 내용의 해시). 읽기만으로 바뀐 것을 가린다 */
export async function readTree(root: string, dir = root, out: Record<string, string> = {}): Promise<Record<string, string>> {
  for (const entry of await readdir(dir, { withFileTypes: true }).catch(() => [])) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) await readTree(root, full, out);
    else out[path.relative(root, full)] = createHash('sha256').update(await readFile(full)).digest('hex');
  }
  return out;
}

/**
 * 읽기 시나리오 하나를 돌려 기준 사진을 만든다. 서버가 읽기만으로 세션 폴더에 쓴 것이 있으면(`disk.changed`)와 docker를 부른 것(`docker`)이 사진에 남는다.
 * `startTarget`만 바꾸면 같은 시나리오를 Node 서버와 Rust 엔진에 돌릴 수 있다
 */
export async function runReadScenario(scenario: ReadScenario, startTarget: (world: World) => Promise<Target>): Promise<BaselineSnapshot> {
  const world = await createWorld(scenario.options ?? {});
  let target: Target | undefined;
  try {
    await scenario.fixtures(world);
    const before = await readTree(world.sessionsDir);
    target = await startTarget(world);
    const reader = new ReadDriver(target.origin, world);
    await scenario.run(reader);
    // 끝나며 쓰는 것까지 사진에 들어가도록 서버를 끈 뒤에 읽는다
    await target.stop();
    target = undefined;
    const after = await readTree(world.sessionsDir);
    const changed = Object.keys({ ...before, ...after })
      .filter((file) => before[file] !== after[file])
      .sort();
    return {
      http: reader.exchanges,
      events: { streams: reader.streams },
      disk: { files: Object.keys(after).sort(), changed },
      docker: summarizeDocker(await world.dockerCalls(), normalizer(world, '\u0000none', {})),
    };
  } finally {
    await target?.stop();
    await world.cleanup();
  }
}
