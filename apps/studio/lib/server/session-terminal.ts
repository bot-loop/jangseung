import { statSync, watch as watchFs } from 'node:fs';
import { mkdtemp, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import {
  AGENT_CODEX_IMAGE,
  AGENT_CODEX_TERMINAL_COMMAND,
  AGENT_SELF_TERMINAL_COMMAND,
  agentCodexFiles,
  agentSelfFiles,
  agentImageExists,
  checkHostGatewayConfig,
  clampTerminalSize,
  commandCodeModLoadRefusal,
  execChecked,
  geminiConfigRefusal,
  geminiUserAuthType,
  geminiVersionRefusal,
  openCodeConfigRefusal,
  defaultAgentGatewayRoot,
  ensureAgentContainer,
  expectedHostGatewayFiles,
  firstPromptArg,
  hostCliPath,
  accountDirEnvName,
  findHostCli,
  findUnhookedCliByArgv,
  hostForeground,
  userStatusLineCommand,
  listProcesses,
  openAgentTerminal,
  processArgv,
  openHostTerminal,
  pauseAgentContainer,
  probeAgentGateway,
  probeHostGateway,
  removeAgentContainer,
  removeAgentGatewayConfig,
  removeHostGatewayConfig,
  unpauseAgentContainer,
  writeAgentGatewayConfig,
  writeHostGatewayConfig,
  type AgentGatewayAddress,
  type AgentSelfProxy,
  type AgentTerminal,
  type HostCli,
  type HostCliKind,
  type HostForeground,
  type ProcessEntry,
  type SelfAgent,
  type TerminalSize,
} from '@jangseung/sandbox';
import { notifyAgentsChanged } from './agents-pulse';
import { revokeModelProxyToken } from './model-proxy';
import { StudioError } from './errors';
import { localFolderAllowed } from './repo-token';
import { commandCodeTerminalReason, containerApiRefusal, containerRunnableBackend, geminiTerminalReason, openCodeTerminalReason, resolveTerminalMode, type TerminalMode } from './terminal-allowed';
import { DraftKeeper, readDraftFile, settleDraftStops, writeDraftFile } from './session-terminal-draft';
import { draftSealFor } from './session-terminal-draft-key';
import { loadScrollbackReplay, ScrollbackKeeper, settleScrollbackStops, type TerminalScrollbackConfig } from './session-terminal-scrollback';
import { armModClock, disarmModClock } from './session-terminal-mod';
import { isStartAnswerKey, startKeysProblem, startScreenPending } from './start-screen';
import { newWatchState, registerWatch, unregisterWatch, watchRound, watchView, type WatchControl, type WatchFileCheck, type WatchPsCheck } from './session-terminal-watch';

/**
 * 세션 터미널(이슈 #673): 세션마다 에이전트 CLI용 컨테이너 하나와 그 안의 가상 터미널 하나를 든다.
 *
 * 화면과는 SSE(출력)와 POST(입력·크기)로 잇는다. 출력은 세션 기록에 남기지 않고(화면 제어 문자가 섞인 바이트다)
 * 최근 것만 메모리에 두어, 화면을 다시 열면 이어서 보이게 한다. 터미널은 화면이 닫혀도 살아 있고, 세션이 멈출 때 닫는다.
 */

/** 다시 연결한 화면에 되돌려 줄 최근 출력의 상한 */
const REPLAY_BYTES = 512 * 1024;
/** 한 번에 받는 입력의 상한. 붙여넣기까지는 받고, 그 이상은 잘못된 요청으로 본다 */
export const MAX_TERMINAL_INPUT = 256 * 1024;
const TERMINAL_ID = 'main';
/** 이 컴퓨터 방식의 관문 설정 파일 이름. host-terminal.ts의 SETTINGS_FILE과 같아야 한다 */
const HOST_SETTINGS_FILE = 'settings.json';
/** 이 컴퓨터 방식에서 관문 폴더에 바뀐 것이 없는지 보는 주기 */
const HOST_WATCH_INTERVAL_MS = 3_000;
/** fs.watch가 준 신호를 검사 한 번으로 모으는 시간 */
const HOST_WATCH_DEBOUNCE_MS = 250;

export type { TerminalMode };

/**
 * 터미널을 여는 방식(JANGSEUNG_TERMINAL): 컨테이너 안의 CLI를 붙이거나, 이 컴퓨터의 CLI를 세션의 작업 복사본에서 띄운다.
 * 비었으면 host(이 컴퓨터 방식, ADR-173 덧붙임), container면 컨테이너, host면 이 컴퓨터, 그 밖은 던진다 — sessionMode와 같은 태도다:
 * 오타가 조용히 다른 방식으로 떨어지지 않는다
 */
export function sessionTerminalMode(env: Record<string, string | undefined> = process.env): TerminalMode {
  // 방식은 열 수 있는지와 같은 판정(resolveTerminalMode)에서 읽는다. 닫힌 서버에서도 올바르게 설정된 방식은 돌려준다 — 정리·관문 주소가 쓴다
  const resolved = resolveTerminalMode(env);
  if (resolved.mode) return resolved.mode;
  throw new StudioError(500, (resolved as { reason: string }).reason);
}

/**
 * 세션 터미널이 띄울 수 있는 백엔드인가. 세션 터미널은 claude-code와 codex를 띄운다(컨테이너 방식의 codex는 에이전트 이미지에 넣은 것, ADR-245).
 * b-studio의 자체 CLI(api, ADR-226)는 이 컴퓨터 방식에서만 띄운다 — 컨테이너에서는 모델 키를 에이전트가 읽을 수 있는 자리에 둘 수밖에 없고 OS 샌드박스도 없어 닫는다(ADR-245).
 * Command Code(ADR-233)와 OpenCode(ADR-241)는 이 컴퓨터 방식이고 실험 기능 스위치가 켜졌을 때만 띄운다. Gemini도 같다(ADR-242)
 * (sessions.ts의 terminalCliKind는 이 컴퓨터 방식의 codex·api가 아니면 claude를 띄운다 — 컨테이너 방식 codex·api를 받으면 엉뚱한 CLI가 뜬다).
 * 이 함수는 터미널 방식 실행을 **받아 주는** 허용 목록이라 모르는 백엔드는 거짓이다. Fleet과 작업 분해가 같은 판정을 쓴다
 */
export function isTerminalRunnableBackend(backend: string, env: Record<string, string | undefined> = process.env): boolean {
  if (backend === 'commandcode') return commandCodeTerminalReason(sessionTerminalMode(env), env) === undefined;
  if (backend === 'gemini') return geminiTerminalReason(sessionTerminalMode(env), env) === undefined;
  if (backend === 'opencode') return openCodeTerminalReason(sessionTerminalMode(env), env) === undefined;
  return containerRunnableBackend(backend, env) || (backend === 'api' && sessionTerminalMode(env) === 'host');
}

/**
 * AI 리뷰의 고침을 세션 터미널로 보낼 수 없는 까닭. 보낼 수 있으면 undefined다(막는 쪽: 모르는 입력은 까닭을 돌려준다).
 * 채팅식으로 돌아가지 않는다(ADR-221): 까닭을 돌려주면 호출한 쪽이 고침 실패로 닫는다.
 * 세션 터미널을 쓸 수 있어야 하고(allowed) 그 백엔드의 터미널 CLI가 있어야 한다. api는 자체 CLI의 키·모델이 정해졌을 때만이다(ADR-226)
 */
export function reviewFixBlockReason(
  input: { allowed: boolean; backend: string; apiKeyReady: boolean; apiKeyError?: string },
  env: Record<string, string | undefined> = process.env,
): string | undefined {
  if (!input.allowed) return '이 서버에서는 세션 터미널을 쓸 수 없어 AI 리뷰의 고침을 보낼 곳이 없습니다(개인 PC 모드가 필요하고, 컨테이너 방식이면 JANGSEUNG_EXPERIMENTAL=1도 필요합니다)';
  if (!isTerminalRunnableBackend(input.backend, env)) {
    if (input.backend === 'api') return '컨테이너 방식 터미널은 api 세션을 띄우지 못해 AI 리뷰의 고침을 보낼 수 없습니다';
    return `${input.backend} 세션은 이 서버의 터미널에서 띄울 수 없어 AI 리뷰의 고침을 보낼 수 없습니다`;
  }
  if (input.backend === 'api' && !input.apiKeyReady) {
    return `API 세션의 자체 CLI가 쓸 키·모델을 정하지 못해 터미널이 열리지 않아 AI 리뷰의 고침을 보낼 수 없습니다${input.apiKeyError ? `: ${input.apiKeyError}` : ' (키를 확인하세요)'}`;
  }
  return undefined;
}

export type TerminalMessage =
  | { kind: 'data'; data: string }
  /** size: 구독하자마자 받는 상태에서만, 터미널이 열려 있을 때 지금 크기다(받은 최근 출력이 그 크기로 그려졌다고 보고 화면을 되살리는 데 쓴다) */
  | { kind: 'status'; state: 'closed' | 'opening' | 'open'; message?: string; size?: { cols: number; rows: number } }
  | { kind: 'exit'; code: number | null }
  /**
   * 터미널 안에 에이전트 CLI가 떠 있는가(CLI의 세션 시작·끝 훅으로 안다). 화면은 떠 있을 때만 다른 패널의 글을 붙여 넣는다 —
   * 셸 프롬프트에 붙여 넣으면 사람이 요청인 줄 알고 누른 Enter가 그 글을 명령으로 실행한다(이슈 #689)
   */
  | { kind: 'cli'; alive: boolean }
  /**
   * 감시가 찾은 위반(관문 파일 변조, 훅 없이 뜬 CLI). 터미널 패널의 경고 줄에 바로 보인다.
   * 다시 연결한 화면에는 마지막 경고를 되풀이하지 않는다(활동 기록에는 세션 이벤트로 남는다)
   */
  | { kind: 'warning'; message: string };

type Listener = (message: TerminalMessage) => void;

interface TerminalState {
  sandboxId: string;
  terminal?: AgentTerminal;
  opening?: Promise<void>;
  chunks: Buffer[];
  bytes: number;
  listeners: Set<Listener>;
  size: TerminalSize;
  /** 에이전트 CLI가 떠 있다고 알려 왔는가. 터미널이 닫히거나 끝나면 거짓으로 돌린다 */
  cli: boolean;
  /**
   * 첫 요청을 CLI 실행 인자로 넘겨 연 시각(#966). CLI가 떴다고 알려 오거나 터미널이 닫히면 지운다.
   * 이 동안 CLI가 뜨지 않으면 시작하며 묻는 창(폴더 신뢰 등)에서 사람을 기다리는 것이다. b-studio는 그 창에 스스로 답하지 않는다(스크립트가 keys로 답할 수는 있다, #1873)
   */
  startPendingSince?: number;
  /**
   * 이 시작 창에 스크립트가 답하는 키(Enter·Esc·숫자)를 이미 보냈는가(#1873). 답한 뒤에는 CLI가 끝나 셸로 떨어질 수 있어 더 보내지 않는다.
   * 터미널을 새로 열 때 지운다
   */
  startAnswered?: boolean;
  /** 지금 터미널의 앞(전경) 프로세스가 무엇인가(백엔드가 foreground를 줄 때만, #1873). 터미널이 끝나거나 닫히면 지운다 */
  foreground?: () => HostForeground;
  /** 열려 있는 터미널의 감시를 멈추는 함수(백엔드가 watch를 줄 때만). 터미널이 끝나거나 닫히면 부른다 */
  watchStop?: () => void;
  /** 그 감시가 밖(실행의 열기·턴 끝)에 내주는 자리. 감시를 멈추면 등록을 지운다 */
  watchControl?: WatchControl;
  /** Command Code의 mod가 불러와졌다는 신호를 기다리는 시계를 푸는 함수(보안 검토, ADR-233). 감시를 멈출 때 같이 푼다 */
  modClockStop?: () => void;
  /**
   * 이 스튜디오 프로세스에서 지금 샌드박스의 터미널을 연 적이 있는가(#872). 처음 열 때만 지난 CLI 대화를 이어 붙인다.
   * 같은 프로세스에서 다시 여는 것은 CLI·셸이 끝났거나 사람이 닫은 뒤라, 일부러 끝낸 대화를 되살리지 않는다
   */
  opened?: boolean;
  /** 입력창에 쓰다 만 글을 지키는 것(ADR-237). 터미널이 열려 있는 동안만 있다 */
  draft?: DraftKeeper;
  /** 쓰다 만 글을 둔 파일(세션 상태 폴더). 터미널이 닫혀도 "쓰다 만 글"을 치우려고 기억한다 */
  draftFile?: string;
  /** 입력창에 되살리지 못해 desk에 보이는 "쓰다 만 글" */
  draftLeftover?: string;
  /** 화면 꼬리를 가려 디스크에 남기는 것(ADR-303). 터미널이 열려 있는 동안만 있다 */
  scrollback?: ScrollbackKeeper;
}

export interface TerminalTarget {
  /** 컨테이너에 붙일 라벨과 이름의 바탕 */
  sandboxId: string;
  /** 작업 복사본(호스트 절대 경로) */
  root: string;
  /** CLI의 홈 볼륨을 나누는 단위 */
  projectId: string;
  /**
   * 홈 볼륨을 사용자별로 가르는 사용자 id(terminalHomeUser). 인증을 켠 서버 방식에서만 있다 — 사람마다 자기 구독으로 컨테이너 안에서 로그인하므로
   * 같은 프로젝트라도 사용자마다 홈 볼륨이 다르다. 개인 PC 방식(인증 없음)은 없고, 옛 볼륨 이름을 그대로 쓴다
   */
  homeUser?: string;
  /**
   * 세션 프로젝트가 선언한 평가 자산(studio.yaml workflow.evaluationAssets). 컨테이너 방식이면 작업 복사본 위에 읽기 전용으로 덮는다.
   * 이 컴퓨터 방식은 마운트가 없어 게이트의 지문 견줌에만 기댄다
   */
  evaluationAssets?: readonly string[];
  /**
   * 세션이 아직 살아 있는가. 세션을 멈추는 일과 터미널을 여는 일이 겹칠 수 있다: 멈추는 쪽이 컨테이너를 지운 뒤에
   * 여는 쪽이 컨테이너를 띄우면, 멈춘 세션의 작업 복사본을 붙인 컨테이너가 남는다. 띄운 뒤에 한 번 더 물어 지운다
   */
  alive?: () => boolean;
  /**
   * 관문(#673 2단계)을 띄우고 그 주소를 돌려준다. 주면 컨테이너에 CLI의 관리 설정(훅, b-studio 도구)과 그 주소를 붙이고,
   * 컨테이너에서 관문에 닿는 것을 확인한 뒤에야 터미널을 연다. 주지 않으면 관문 없는 터미널이다(테스트와 옛 호출자)
   */
  gateway?: () => Promise<AgentGatewayAddress>;
  /** 이 컴퓨터 방식에서 띄울 CLI(#825). 없으면 claude다. 컨테이너 방식은 claude와 codex만 쓴다 */
  cli?: HostCliKind;
  /** 세션의 백엔드. 컨테이너 방식은 허용 목록(claude-code·codex)에 없거나 모르면 띄우지 않는다(ADR-245). sessionTerminalTarget이 늘 채운다 */
  backend?: string;
  /**
   * API 모드 세션이면 있다(ADR-226): 이 컴퓨터 방식에서 claude 대신 b-studio의 자체 CLI를 띄운다. 모델과 키를 돌려주고, 키가 없으면 던진다 —
   * 곧바로 끝나는 CLI를 띄워 놓고 화면에 아무 말도 하지 않는 것보다 터미널을 열지 않고 이유를 알린다. 컨테이너 방식은 받지 않는다
   */
  selfAgent?: () => Promise<SelfAgent['model']>;
  /**
   * 컨테이너 방식의 API 모드 세션이면 있다(ADR-247): 컨테이너의 자체 CLI가 쓸 모델 설정과 서버 프록시 주소·세션 토큰을 돌려준다. **모델 키는 돌려주지 않는다** —
   * 컨테이너에는 키가 없고, 서버가 프록시에서 키를 붙인다. 설정이 맞지 않으면 던진다
   */
  selfAgentProxy?: () => Promise<AgentSelfProxy>;
  /** 이어 붙일 지난 CLI 대화 id(#872). 훅으로 받아 세션 기록에 남긴 것이다. 터미널을 열 때 한 번 묻는다 */
  resumeConversation?: () => string | undefined;
  /**
   * 세션의 AI 계정의 설정 폴더(#885). 기본 계정이면 undefined다. 계정이 목록에서 빠졌으면 던진다 — 다른 계정으로 띄우지 않는다.
   * 이 컴퓨터 방식은 감싸개가 CLAUDE_CONFIG_DIR·CODEX_HOME으로 넘긴다. 컨테이너 방식은 기본 계정만 쓴다
   */
  accountDir?: () => Promise<string | undefined>;
  /** CLI를 처음 띄울 때 넘길 모델(#988). 세션에 고른 모델이 있을 때만 있다. 없으면 CLI 기본 모델이다 */
  model?: string;
  /**
   * 띄울 때 고르는 모델(#1842). 세션 모델이 "자동"이면 있다: 새로 띄울 때마다 첫 요청 글로 한 번 묻고, 돌려준 모델로 띄운다(`model` 대신).
   * `opened`는 터미널이 열린 뒤에만 부른다(고른 단계를 기억하고 알린다). 열지 못하면 부르지 않는다
   */
  resolveModel?: (initialPrompt: string | undefined) => Promise<{ model?: string; opened?: () => void }>;
  /**
   * 입력창에 쓰다 만 글을 저장·복원할 파일(세션 상태 폴더, ADR-237). 입력창 모양을 확인한 CLI(claude)일 때만 준다.
   * 이어 붙이기를 받는 백엔드(이 컴퓨터 방식)에서만 쓴다. 주지 않으면 화면을 읽지도 저장하지도 않는다
   */
  draftFile?: string;
  /**
   * 화면 꼬리를 가려 저장·재생할 설정(이슈 #1669, ADR-303). 파일과 가림 함수가 함께 온다. 주지 않으면 화면을 디스크에 남기지 않는다.
   * 모든 백엔드가 같은 터미널 코드를 거치므로 컨테이너 방식도 받는다(그 방식으로는 따로 확인하지 않았다)
   */
  scrollback?: TerminalScrollbackConfig;
  /**
   * 감시가 위반(관문 파일 변조, 훅 없이 뜬 CLI)을 찾았을 때 부른다. 세션은 이 실행을 실패로 닫고 되돌린다(이슈 #695)
   */
  onViolation?: (reason: string) => void;
}

/**
 * 감시를 멈추는 함수. 실행의 열기와 턴 끝에 닿는 감시(ADR-219)는 이 함수에 달아 둔 `watchControl`로 내준다 — 달지 않은 감시(가짜, 옛 호출자)는 그 자리에 닿지 않는다
 */
export type WatchStop = (() => void) & { watchControl?: WatchControl };

/** 터미널을 여는 자리(테스트가 가짜를 끼운다) */
export interface TerminalBackend {
  /** 터미널이 붙을 자리를 준비하고 그 자리를 가리키는 값을 돌려준다(컨테이너 이름, 또는 관문 설정 폴더) */
  prepare(target: TerminalTarget, gateway?: AgentGatewayAddress): Promise<string>;
  open(place: string, options: { id: string; size: TerminalSize; target: TerminalTarget; initialPrompt?: string; resumeConversation?: string }): AgentTerminal | Promise<AgentTerminal>;
  /**
   * 터미널을 열 때 첫 요청을 CLI 실행 인자로 넘길 수 있는가(#836). 이 컴퓨터 방식과 컨테이너 방식이 받는다. 받지 않는 백엔드에는 넘기지 않는다
   */
  readonly acceptsInitialPrompt?: boolean;
  /**
   * 터미널을 열 때 지난 CLI 대화를 이어 붙일 수 있는가(#872). 이 컴퓨터 방식만 받는다.
   * 컨테이너 방식은 CLI의 대화 기록이 컨테이너의 홈 볼륨에 있어 따로 확인하지 않았다
   */
  readonly acceptsResume?: boolean;
  /** 준비한 것(컨테이너, 관문 설정)을 지운다 */
  remove(sandboxId: string): Promise<void>;
  /** 그 자리에서 관문에 닿는가 */
  reachable(place: string): Promise<boolean>;
  /**
   * 터미널을 열기 전에 이 CLI를 띄워도 되는지 본다(보안 검토, ADR-233). 띄울 수 없으면 사용자에게 보일 까닭을, 괜찮으면 undefined를 돌려준다.
   * 까닭이 있으면 관문도 터미널도 만들지 않고 409로 거절한다. 읽지 못한 것은 괜찮다고 말하지 않는다(던지면 거절이다). 두지 않은 백엔드는 이 검사를 받지 않는다
   */
  preflight?(target: TerminalTarget): Promise<string | undefined>;
  /** 닿지 못할 때 사용자에게 보일 글 */
  readonly unreachable: string;
  /**
   * 열린 터미널을 감시한다. 위반을 찾으면 report를 부른다. 돌려준 함수로 멈춘다.
   * 관문을 쓰지 않는 백엔드(컨테이너)는 이 메서드를 두지 않는다 — 관리 설정이 읽기 전용 마운트라 필요 없다
   */
  watch?(place: string, terminal: AgentTerminal, target: TerminalTarget, report: (reason: string) => void): WatchStop;
  /**
   * 열린 터미널의 앞(전경) 프로세스가 우리 설정으로 뜬 CLI인가(#1873). 시작 창 키를 열어 주는 근거다(여는 쪽). 확인하지 못하면 unknown을 준다.
   * 이 컴퓨터 방식의 claude만 둔다. 두지 않은 백엔드(컨테이너)는 모름이라 시작 창 키를 보내지 않는다
   */
  foreground?(place: string, terminal: AgentTerminal): HostForeground;
  /**
   * 검사 구간(Stop 훅의 게이트) 동안 그 세션의 에이전트 컨테이너를 멈추고 푼다(이슈 #765).
   * 멈출 컨테이너가 없는 이 컴퓨터 방식은 두지 않는다 — 그 한계는 sessions.ts의 Stop 훅 게이트에 적었다
   */
  pause?(sandboxId: string): Promise<void>;
  unpause?(sandboxId: string): Promise<void>;
}

/** 검사 동안 에이전트 컨테이너를 멈추고 푸는 자리. 지금 방식의 백엔드가 두 메서드를 두었을 때만 있다 */
export interface TerminalPause {
  pause(sandboxId: string): Promise<void>;
  unpause(sandboxId: string): Promise<void>;
}

/** 컨테이너를 지우고, 그것이 실패해도 토큰이 든 관문 설정은 지운다 */
export async function removeContainerAndConfig(
  sandboxId: string,
  removeContainer: (id: string) => Promise<void> = removeAgentContainer,
  removeConfig: (id: string) => Promise<void> = removeAgentGatewayConfig,
): Promise<void> {
  try {
    await removeContainer(sandboxId);
  } finally {
    // 토큰이 든 설정을 남겨 두지 않는다. 컨테이너 지우기가 실패해도 지운다
    await removeConfig(sandboxId).catch(() => {});
  }
}

/** 컨테이너 백엔드가 터미널을 열 때 openAgentTerminal에 넘길 값. 첫 요청은 호스트 방식과 같은 꼴(firstPromptArg)로 맞춘다 */
export function containerOpenOptions(
  options: { id: string; size: TerminalSize; initialPrompt?: string },
  cli?: HostCliKind,
  backend?: string,
): { id: string; size: TerminalSize; firstPrompt?: string; command?: string } {
  return {
    id: options.id,
    size: options.size,
    ...(options.initialPrompt !== undefined ? { firstPrompt: firstPromptArg(options.initialPrompt) } : {}),
    // api(자체 CLI)는 이미지의 번들을, codex는 이미지의 codex를 감싸개로 띄우는 명령을 쓴다. 그 밖(claude)은 기본 명령이다
    ...(backend === 'api' ? { command: AGENT_SELF_TERMINAL_COMMAND } : cli === 'codex' ? { command: AGENT_CODEX_TERMINAL_COMMAND } : {}),
  };
}

/**
 * 컨테이너 방식에서 띄우기 전에 볼 것(ADR-245). codex·api(자체 CLI)는 이미지에 든 CLI를 쓰므로 그 이미지가 이 도커에 있어야 한다 — 없으면 `docker run`이 이름을 레지스트리에서 찾다가 알아보기 어려운 오류로 끝난다.
 * 까닭이 있으면 거절하고(409), 이미지 확인이 답하지 못한 것도 없는 것으로 본다(`agentImageExists`). claude는 이미지 확인이 없다(기본 이미지에 홈 볼륨 설치). 먼저 백엔드가 컨테이너가 띄울 수 있는 것인지 본다.
 * api는 모델 프록시가 설정됐을 때만 띄운다(ADR-247) — 설정이 없으면 까닭을 적어 거절한다
 */
export async function containerPreflight(
  target: Pick<TerminalTarget, 'cli' | 'backend'>,
  imageExists: (image: string) => Promise<boolean> = agentImageExists,
  env: Record<string, string | undefined> = process.env,
): Promise<string | undefined> {
  // 허용 목록: 백엔드를 모르거나 컨테이너가 띄울 수 없으면 claude로 대신 띄우지 않고 거절한다
  if (target.backend === undefined || !containerRunnableBackend(target.backend, env)) {
    if (target.backend === 'api') return containerApiRefusal(env) ?? '컨테이너 방식 터미널이 api 세션을 띄우지 못합니다';
    return `컨테이너 방식 터미널은 ${target.backend ?? '알 수 없는'} 세션을 띄우지 못합니다(claude-code, codex, 모델 프록시를 설정한 api만 띄웁니다)`;
  }
  if (target.cli !== 'codex' && target.backend !== 'api') return undefined;
  if (await imageExists(AGENT_CODEX_IMAGE)) return undefined;
  return `${target.backend === 'api' ? '자체 CLI' : 'codex'}용 에이전트 이미지(${AGENT_CODEX_IMAGE})가 이 도커에 없습니다. 운영자가 \`pnpm agent-image:build\`로 만든 뒤 다시 여세요`;
}

const DOCKER_BACKEND: TerminalBackend = {
  prepare: async (target, gateway) => {
    // 컨테이너의 CLI 로그인은 컨테이너 홈 볼륨에 있다. 이 컴퓨터의 계정 폴더를 붙이지 않는다
    if (await target.accountDir?.()) throw new Error('컨테이너 방식 터미널은 기본 계정만 씁니다. 다른 계정은 이 컴퓨터 방식(JANGSEUNG_TERMINAL=host)에서 씁니다');
    const codex = target.cli === 'codex';
    const self = target.backend === 'api';
    // codex의 훅·도구·텔레메트리는 관문 폴더의 감싸개가 붙인다. 관문 없이는 띄우지 않고 claude로 대신하지도 않는다
    if (codex && !gateway) throw new StudioError(409, '컨테이너 방식 codex 터미널은 관문 없이 열 수 없습니다');
    // 자체 CLI의 훅·프록시 설정은 관문 폴더에 있다. 관문·프록시 설정 없이는 띄우지 않고, claude로 대신하지도 않는다
    // (띄우기 전 검사 containerPreflight가 같은 판정을 이미 했다 — 여기서 다시 막는다: 호출한 쪽이 달라져도 키 없는 컨테이너만 열린다)
    let selfFiles: Record<string, string> = {};
    if (self) {
      if (!gateway) throw new StudioError(409, '컨테이너 방식 API 모드 터미널은 관문 없이 열 수 없습니다');
      const refused = containerApiRefusal();
      if (refused) throw new StudioError(409, refused);
      if (!target.selfAgentProxy) throw new StudioError(409, '컨테이너 방식 API 모드 터미널의 모델 프록시 설정이 없어 열 수 없습니다');
      selfFiles = agentSelfFiles(await target.selfAgentProxy());
    }
    return ensureAgentContainer(target.sandboxId, target.root, {
      projectId: target.projectId,
      ...(target.homeUser !== undefined ? { userId: target.homeUser } : {}),
      ...(target.evaluationAssets ? { evaluationAssets: target.evaluationAssets } : {}),
      ...(codex ? { image: AGENT_CODEX_IMAGE, codexEtc: true } : self ? { image: AGENT_CODEX_IMAGE } : {}),
      ...(gateway ? { gatewayDir: await writeAgentGatewayConfig(target.sandboxId, gateway, defaultAgentGatewayRoot(), codex ? agentCodexFiles(gateway) : selfFiles) } : {}),
    });
  },
  preflight: (target) => containerPreflight(target),
  // 첫 요청은 호스트 방식과 같은 꼴(firstPromptArg)로 맞춰 환경 변수로만 넘긴다. 컨테이너의 CLI 실행 인자로 쓰이지만 호스트의 인자 배열에는 들어가지 않는다
  open: (place, options) => openAgentTerminal(place, containerOpenOptions(options, options.target.cli, options.target.backend)),
  acceptsInitialPrompt: true,
  remove: (sandboxId) => removeContainerAndConfig(sandboxId),
  reachable: (place) => probeAgentGateway(place),
  unreachable: '컨테이너에서 jangseung에 닿지 못합니다. 이 도커 환경에서는 컨테이너가 이 컴퓨터의 루프백 주소(host.docker.internal)에 닿아야 세션 터미널을 쓸 수 있습니다',
  pause: (sandboxId) => pauseAgentContainer(sandboxId),
  unpause: (sandboxId) => unpauseAgentContainer(sandboxId),
};

/** 이 컴퓨터 방식에서 prepare가 쓴 관문. 감시(watch)가 폴더 경로를 열쇠로 꺼내 쓴다 */
interface HostGatewayWatch {
  address: AgentGatewayAddress;
  cli: HostCli;
  root: string;
  expected: Record<string, { content: string; mode: number }>;
}
// 개발 서버의 HMR로 모듈이 다시 로드돼도 기억한 관문을 잃지 않도록 전역에 둔다(터미널과 같은 이유)
const gatewayStore = globalThis as typeof globalThis & { __bStudioHostGateways?: Map<string, HostGatewayWatch> };
const hostGateways = (gatewayStore.__bStudioHostGateways ??= new Map());

/** 관문을 쓸 때 기억한 계정 폴더를 PTY 환경에도 둔다(#885). 감싸개가 같은 값을 CLI에 넘긴다 */
function hostAccountEnv(cli: HostCli | undefined): Record<string, string> {
  const name = cli ? accountDirEnvName(cli.kind) : undefined;
  return cli?.configDir && name ? { [name]: cli.configDir } : {};
}

/**
 * 자체 CLI의 진입점과 tsx 로더(저장소 체크아웃의 것). 스튜디오는 저장소의 `apps/studio`에서 돈다(projects.ts와 같은 기준).
 * 둘 다 일반 파일이어야 한다 — 없으면 실행기가 뜨자마자 끝나므로 터미널을 열지 않고 어디를 봤는지 알린다
 */
export function resolveSelfAgentPaths(repoRoot: string = path.join(process.cwd(), '../..')): { entry: string; loader: string } {
  const entry = path.resolve(repoRoot, 'apps/cli/src/agent-tty.ts');
  const loader = path.resolve(repoRoot, 'node_modules/tsx/dist/loader.mjs');
  for (const file of [entry, loader]) {
    let isFile = false;
    try {
      isFile = statSync(file).isFile();
    } catch {
      // 없다
    }
    if (!isFile) throw new StudioError(409, `이 컴퓨터에서 jangseung 자체 CLI를 찾지 못했습니다. 저장소 체크아웃에서 스튜디오를 띄웠는지 확인하세요 (찾은 자리: ${file})`);
  }
  return { entry, loader };
}

/**
 * 이 컴퓨터 방식 터미널의 앞(전경) 프로세스(#1873, 여는 쪽이라 좁게). place는 관문 폴더, cli는 그 관문에 기억한 CLI다.
 * claude(지원 경로)만 본다: 자체 CLI·다른 CLI는 시작 창과 붙은 자리를 확인하지 않아 모름이다. 관문 없이 연 터미널, 기억한 관문이 없으면 모름이다.
 * 동기로 답한다: 부르는 쪽이 이 답과 쓰기 사이에 기다리지 않게 한다
 */
export function hostTerminalForeground(place: string, cli: HostCli | undefined, terminal: AgentTerminal, readArgv?: (pid: number) => string[] | null): HostForeground {
  if (!place || !cli || cli.kind !== 'claude' || cli.selfAgent) return 'unknown';
  const host = terminal as AgentTerminal & { pid?: number; foregroundPgid?: () => number | undefined; shellJobControl?: boolean };
  return hostForeground({
    shellPid: host.pid,
    group: host.foregroundPgid?.(),
    settingsPath: path.join(place, HOST_SETTINGS_FILE),
    // 작업 제어를 하는 셸(zsh)로 띄웠다는 표시가 없으면 셸이 앞이어도 CLI가 끝났다고 보지 않는다(bash는 CLI가 셸 그룹에서 돈다)
    jobControl: host.shellJobControl === true,
    ...(readArgv ? { readArgv } : {}),
  });
}

const HOST_BACKEND: TerminalBackend = {
  prepare: async (target, gateway) => {
    // 방어선: 이 컴퓨터 방식은 서버 컴퓨터에서 에이전트 CLI를 띄운다. 호출한 쪽의 판정이 어긋나도 인증을 켠 서버에서는 여기서 거절한다
    if (!localFolderAllowed()) throw new StudioError(403, '이 컴퓨터 방식 세션 터미널은 인증을 끈 개인 PC 모드에서만 준비할 수 있습니다');
    // CLI를 먼저 찾는다. 못 찾으면 그 오류가 그대로 화면에 간다(터미널을 열어 놓고 "명령을 찾을 수 없음"을 보이지 않는다)
    // API 모드 세션은 이 컴퓨터에 깔린 CLI가 아니라 자체 CLI를 띄운다. 계정 폴더·사용자 상태 줄은 claude의 것이라 쓰지 않는다
    const self = await target.selfAgent?.();
    const configDir = self ? undefined : await target.accountDir?.();
    // Command Code는 기본 계정만 쓴다. 다른 계정을 고른 세션을 기본 계정으로 조용히 띄우지 않는다
    if (target.cli === 'commandcode' && configDir) throw new StudioError(409, 'Command Code 터미널은 기본 계정만 씁니다. 세션의 AI 계정을 기본으로 바꾸세요');
    if (target.cli === 'gemini' && configDir) throw new StudioError(409, 'Gemini 터미널은 기본 계정만 씁니다. 세션의 AI 계정을 기본으로 바꾸세요');
    if (target.cli === 'opencode' && configDir) throw new StudioError(409, 'OpenCode 터미널은 기본 계정만 씁니다. 세션의 AI 계정을 기본으로 바꾸세요');
    let cli: HostCli;
    if (self) {
      // cliPath는 관문 폴더를 안 뒤에 실행기 경로로 정해진다(hostCliPath). 감시는 그 경로를 CLI의 이름으로 본다
      cli = { kind: 'claude', cliPath: '', nodePath: process.execPath, selfAgent: { ...resolveSelfAgentPaths(), model: self } };
    } else {
      const found = await findHostCli(process.env, target.cli ?? 'claude');
      // 사용자의 Claude 상태 줄은 b-studio 상태 줄이 이어 부른다(#920). 읽기만 한다
      const statusLine = found.kind === 'claude' ? await userStatusLineCommand(configDir) : undefined;
      // Gemini는 사용자가 쓰던 로그인 방식만 읽어 우리 설정에 옮긴다(읽기만 한다). 없으면 CLI가 처음에 묻는다
      const geminiAuthType = found.kind === 'gemini' ? await geminiUserAuthType(process.env.HOME ?? process.env.USERPROFILE) : undefined;
      cli = { ...found, ...(configDir ? { configDir } : {}), ...(statusLine ? { statusLine } : {}), ...(geminiAuthType ? { geminiAuthType } : {}) };
    }
    if (!gateway) {
      // 자체 CLI의 훅·모델 파일은 관문 폴더에 있다. 관문 없이는 띄울 수 없고, claude로 대신하지도 않는다
      if (self) throw new StudioError(409, 'API 모드 터미널은 관문 없이 열 수 없습니다');
      return '';
    }
    const root = defaultAgentGatewayRoot();
    const dir = await writeHostGatewayConfig(target.sandboxId, gateway, cli, root);
    if (cli.selfAgent) cli = { ...cli, cliPath: hostCliPath(dir, cli) };
    // 감시가 꺼내 쓸 것을 폴더 경로로 기억한다. 기대 파일(내용·권한의 근거)을 여기서 한 번 만들어 두고 검사·복구에 쓴다
    hostGateways.set(dir, { address: gateway, cli, root, expected: expectedHostGatewayFiles(gateway, dir, cli) });
    return dir;
  },
  open: (place, options) =>
    openHostTerminal({
      id: options.id,
      size: options.size,
      cwd: options.target.root,
      gatewayDir: place || undefined,
      cli: options.target.cli ?? 'claude',
      accountEnv: hostAccountEnv(hostGateways.get(place)?.cli),
      ...(options.initialPrompt !== undefined ? { initialPrompt: options.initialPrompt } : {}),
      ...(options.resumeConversation !== undefined ? { resumeConversation: options.resumeConversation } : {}),
      ...(options.target.model !== undefined ? { model: options.target.model } : {}),
    }),
  acceptsInitialPrompt: true,
  acceptsResume: true,
  // Command Code는 설정(`mods.disableAll`·`mods.disabled`)이 `--mod`로 준 mod를 끌 수 있고 작업 폴더·사용자 설정과 mods 폴더가 다른 mod를 붙일 수 있다.
  // 터미널 환경이 CLI에 내려주는 HOME으로 같은 자리를 읽는다. 읽다 던지면 열지 않는다(통과로 읽지 않는다)
  // OpenCode(ADR-241)는 설정 어디에서든 다른 플러그인이 붙으면 우리 훅 뒤에 도구 입력을 바꿔 쓸 수 있다. 같은 자리에서 전역·작업 폴더·`.opencode`·관리형 설정과 플러그인 폴더를 읽는다
  preflight: async (target) => {
    // Gemini(ADR-242): 훅이 있는 판인지, 설정이 우리 훅을 끄거나 다른 훅을 더하지 않는지. 확인하지 못하면 열지 않는다
    if (target.cli === 'gemini') {
      try {
        const found = await findHostCli(process.env, 'gemini');
        // 판을 읽는 `--version`이 사용자의 ~/.gemini에 쓰지 않게 홈을 임시 폴더로 바꿔 부른다
        const scratch = await mkdtemp(path.join(tmpdir(), 'b-studio-gemini-version-'));
        try {
          const refusal = await geminiVersionRefusal(found.cliPath, (file, args) => execChecked(file, args, { timeoutMs: 15_000, env: { PATH: process.env.PATH ?? '', HOME: scratch, GEMINI_CLI_HOME: scratch } as NodeJS.ProcessEnv }));
          return refusal ?? (await startupConfigRefusal('gemini', target.root));
        } finally {
          await rm(scratch, { recursive: true, force: true }).catch(() => undefined);
        }
      } catch (error) {
        return `Gemini의 판과 설정을 확인하지 못해 터미널을 열지 않았습니다: ${error instanceof Error ? error.message : String(error)}`;
      }
    }
    if (target.cli === 'opencode') {
      try {
        return await startupConfigRefusal('opencode', target.root);
      } catch (error) {
        return `OpenCode의 설정을 확인하지 못해 터미널을 열지 않았습니다: ${error instanceof Error ? error.message : String(error)}`;
      }
    }
    if ((target.cli ?? 'claude') !== 'commandcode') return undefined;
    try {
      return await commandCodeModLoadRefusal({ cwd: target.root, home: process.env.HOME ?? process.env.USERPROFILE });
    } catch (error) {
      return `Command Code의 설정을 확인하지 못해 터미널을 열지 않았습니다: ${error instanceof Error ? error.message : String(error)}`;
    }
  },
  remove: (sandboxId) => removeHostGatewayConfig(sandboxId),
  // 기억한 관문의 기대 파일로 쓴 그대로인지 먼저 본다(없으면 거짓). 감시가 쓰는 것과 같은 `expected`다(#1595)
  reachable: (place) => {
    const saved = hostGateways.get(place);
    return probeHostGateway(place, saved?.expected, process.execPath, saved?.cli.kind ?? 'claude');
  },
  unreachable: '이 컴퓨터에서 jangseung의 관문에 닿지 못합니다. 스튜디오를 다시 띄운 뒤 터미널을 다시 여세요',
  /** 앞(전경) 프로세스가 우리 설정으로 뜬 claude인가(#1873, 여는 쪽). 규칙은 hostTerminalForeground */
  foreground: (place, terminal) => hostTerminalForeground(place, place ? hostGateways.get(place)?.cli : undefined, terminal),
  /**
   * 이 컴퓨터 방식에서는 CLI가 관문 파일을 고칠 수 있고, 셸에서 훅 없이 CLI를 직접 띄울 수 있다.
   * 미리 막을 수 없으니 관문 파일이 쓴 그대로인지 계속 보고, 훅 없이 뜬 CLI가 있으면 알린다(감지·복구)
   */
  watch: (place, terminal, target, report) => {
    // 관문 없이 연 터미널(place가 빈 값)은 감시하지 않는다
    if (!place) return () => {};
    const saved = hostGateways.get(place);
    // 개발 서버가 모듈을 다시 읽으면 기억한 관문이 비어 있을 수 있다. 조용히 넘어가면 감시가 꺼진 것을 모른다
    if (!saved) {
      report('관문 감시를 시작하지 못했습니다(기억한 관문이 없습니다). 터미널을 닫았다가 다시 여세요');
      // 감시가 꺼진 채로 턴이 통과로 닫히지 않게, 믿을 수 없다고 말하는 감시를 내준다
      const stop: WatchStop = () => {};
      stop.watchControl = { view: () => ({ live: [], problems: ['관문 감시를 시작하지 못했습니다(기억한 관문이 없습니다)'] }), recheck: async () => {} };
      return stop;
    }
    const { address, cli, root, expected } = saved;
    const settingsPath = path.join(place, HOST_SETTINGS_FILE);
    // PTY의 pid. 이 아래에서 도는 프로세스 중 훅 없는 CLI를 찾는다. 모르면 프로세스 검사를 "할 수 없음"으로 둔다(통과가 아니다, N20)
    const rootPid = (terminal as AgentTerminal & { pid?: number }).pid;
    // 감시 상태의 전이는 코어가 한다(ADR-219). 여기는 검사하고 결과를 넘길 뿐이다
    let state = newWatchState(cli.kind);
    let stopped = false;
    let debounce: NodeJS.Timeout | undefined;
    let running: Promise<void> | undefined;
    let rerun = false;

    const inspectFiles = async (): Promise<WatchFileCheck> => {
      // 관문 파일 검사. 던지면 이 회차는 "확인하지 못함"이다
      let changed: string[];
      try {
        changed = await checkHostGatewayConfig(place, expected);
      } catch {
        return { kind: 'failed' };
      }
      if (changed.length === 0) return { kind: 'clean' };
      // 쓴 그대로 되돌린다. 되돌리지 못하면 되돌렸다고 말하지 않는다(사유를 함께 남긴다)
      try {
        await writeHostGatewayConfig(target.sandboxId, address, cli, root);
        return { kind: 'changed', names: changed };
      } catch (error) {
        return { kind: 'changed', names: changed, restoreError: error instanceof Error ? error.message : String(error) };
      }
    };

    const inspectProcesses = async (): Promise<WatchPsCheck> => {
      if (rootPid === undefined) return { kind: 'unavailable' };
      try {
        const processes: ProcessEntry[] = await listProcesses();
        // claude는 진짜 argv로, argv를 읽지 못하면 던져 이 회차의 검사를 실패(믿을 수 없음)로 둔다. 통과로 두지 않는다
        const found = findUnhookedCliByArgv(rootPid, processes, { settingsPath, cliPath: cli.cliPath, kind: cli.kind, ...(cli.selfAgent ? { selfAgent: cli.selfAgent } : {}) }, processArgv);
        return found === undefined ? { kind: 'unavailable' } : { kind: 'listed', pids: found.map((entry) => entry.pid) };
      } catch {
        return { kind: 'failed' };
      }
    };

    const inspect = async (): Promise<void> => {
      const file = await inspectFiles();
      const ps = await inspectProcesses();
      const round = watchRound(state, file, ps);
      state = round.state;
      for (const reason of round.reports) report(reason);
    };

    // 주기 검사와 fs.watch 신호의 검사가 겹쳐 돌지 않게 한다. 돌고 있으면 끝난 뒤 한 번만 다시 돈다. 돌려주는 약속은 "이 부름 뒤에 시작한 검사가 끝났다"까지 기다린다
    const check = (): Promise<void> => {
      if (stopped) return Promise.resolve();
      if (running) {
        rerun = true;
        return running;
      }
      const current = (async () => {
        try {
          do {
            rerun = false;
            await inspect();
          } while (rerun && !stopped);
        } finally {
          running = undefined;
        }
      })();
      running = current;
      return current;
    };
    const checkQuietly = (): void => void check().catch((error: unknown) => console.error('[b-studio] 관문 감시 검사가 실패했습니다', error));

    // fs.watch가 신호를 줄 때마다 곧바로 검사하지 않고 250ms로 모은다
    const schedule = (): void => {
      if (stopped) return;
      if (debounce) clearTimeout(debounce);
      debounce = setTimeout(checkQuietly, HOST_WATCH_DEBOUNCE_MS);
    };
    // 관문 폴더와, 기대 파일이 놓인 폴더들(재귀 아님). 파일이 있는 자리에서 신호가 오게 한다
    const watchedDirs = new Set<string>([place]);
    for (const name of Object.keys(expected)) {
      const dir = path.dirname(name);
      if (dir && dir !== '.') watchedDirs.add(path.join(place, dir));
    }
    const watchers: Array<{ close(): void }> = [];
    for (const dir of watchedDirs) {
      try {
        watchers.push(watchFs(dir, schedule));
      } catch {
        // 폴더가 아직 없을 수 있다(주기 검사가 다음 회차에 잡는다)
      }
    }
    const timer = setInterval(checkQuietly, HOST_WATCH_INTERVAL_MS);
    const stop: WatchStop = () => {
      stopped = true;
      clearInterval(timer);
      if (debounce) clearTimeout(debounce);
      for (const watcher of watchers) {
        try {
          watcher.close();
        } catch {
          // 이미 닫혔다
        }
      }
      if (hostGateways.get(place) === saved) hostGateways.delete(place);
    };
    stop.watchControl = { view: () => watchView(state), recheck: check };
    return stop;
  },
};

/**
 * 이 폴더에서 이 CLI를 띄워도 되는가(설정이 우리 훅·플러그인을 끄거나 다른 것을 더하지 않는가). 터미널을 열기 전 검사(`preflight`)와
 * 감싸개의 exec 직전 검사(관문의 `/startup-check`)가 **같은 코드**를 쓴다(#1475): 열린 셸에서 CLI를 다시 띄울 때 두 판정이 갈라지지 않게 한다. 거절하는 글을 돌려주고 열어도 되면 undefined다
 */
export async function startupConfigRefusal(cli: 'opencode' | 'gemini', cwd: string): Promise<string | undefined> {
  if (cli === 'gemini') return geminiConfigRefusal({ cwd });
  return openCodeConfigRefusal({ cwd, home: process.env.HOME ?? process.env.USERPROFILE, xdgConfigHome: process.env.XDG_CONFIG_HOME });
}

/**
 * 관문의 `/startup-check` 답. 감싸개가 보낸 CLI 이름과 작업 폴더를 받아 세션의 작업 복사본 안인지 보고(링크를 푼 경로로 견준다, 밖이면 거절)
 * `startupConfigRefusal`을 돌린다. 모르는 CLI·꼴이 다른 입력·폴더를 확인하지 못함은 모두 거절이다(열린 쪽은 "확인했고 문제가 없다"뿐)
 */
export async function startupCheckAnswer(workDir: string, input: Readonly<Record<string, unknown>>): Promise<string | undefined> {
  const { cli, cwd } = input;
  if (cli !== 'opencode' && cli !== 'gemini') return '모르는 CLI라 시작 파일을 검사하지 못해 띄우지 않았습니다';
  if (typeof cwd !== 'string' || cwd === '' || !path.isAbsolute(cwd)) return '작업 폴더를 알 수 없어 시작 파일을 검사하지 못해 띄우지 않았습니다';
  try {
    const [realCwd, realRoot] = await Promise.all([realpath(cwd), realpath(workDir)]);
    const relative = path.relative(realRoot, realCwd);
    if (relative.startsWith('..') || path.isAbsolute(relative)) return `${cwd}은(는) 세션의 작업 폴더 밖이라 띄우지 않았습니다`;
    return await startupConfigRefusal(cli, realCwd);
  } catch (error) {
    return `시작 파일을 검사하지 못해 띄우지 않았습니다(${error instanceof Error ? error.message : String(error)})`;
  }
}

/** 지금 방식에 맞는 백엔드. 부를 때 정해진다 — 스튜디오를 다른 방식으로 띄우면 그 방식으로 연다 */
export function terminalBackend(mode: TerminalMode = sessionTerminalMode()): TerminalBackend {
  return mode === 'host' ? HOST_BACKEND : DOCKER_BACKEND;
}

/**
 * 검사 동안 에이전트 컨테이너를 멈추고 푸는 자리를 지금 백엔드에서 꺼낸다.
 * 두 메서드를 두지 않은 방식(이 컴퓨터)은 undefined다 — 멈출 컨테이너가 없다
 */
export function terminalPause(mode: TerminalMode = sessionTerminalMode(), backend: TerminalBackend = terminalBackend(mode)): TerminalPause | undefined {
  if (!backend.pause || !backend.unpause) return undefined;
  return { pause: (sandboxId) => backend.pause!(sandboxId), unpause: (sandboxId) => backend.unpause!(sandboxId) };
}

/**
 * 앞 방식이 남긴 찌꺼기(컨테이너, 토큰이 든 관문 설정)를 지운다. 스튜디오를 다른 방식으로 다시 띄웠을 때 두 방식을 모두 치운다.
 * 한쪽이 실패해도 다른 쪽을 부른다
 */
export async function removeTerminalLeftovers(sandboxId: string, backends: readonly TerminalBackend[] = [DOCKER_BACKEND, HOST_BACKEND]): Promise<void> {
  await Promise.allSettled(backends.map((backend) => backend.remove(sandboxId)));
}

// 개발 서버의 HMR로 모듈이 다시 로드돼도 열린 터미널을 잃지 않도록 전역에 둔다
const globalStore = globalThis as typeof globalThis & { __bStudioTerminals?: Map<string, TerminalState> };
const terminals = (globalStore.__bStudioTerminals ??= new Map());

/** 세션마다 상태는 하나다. 구독이 먼저 오든 열기가 먼저 오든 같은 것을 쓴다 */
function stateFor(sessionId: string): TerminalState {
  let state = terminals.get(sessionId);
  if (!state) {
    state = { sandboxId: '', chunks: [], bytes: 0, listeners: new Set(), size: clampTerminalSize({}), cli: false };
    terminals.set(sessionId, state);
  }
  return state;
}

function emit(state: TerminalState, message: TerminalMessage): void {
  for (const listener of state.listeners) {
    try {
      listener(message);
    } catch {
      // 구독자 하나의 오류가 다른 구독자에게 번지지 않게 한다
    }
  }
}

function remember(state: TerminalState, chunk: Buffer): void {
  state.chunks.push(chunk);
  state.bytes += chunk.length;
  while (state.bytes > REPLAY_BYTES && state.chunks.length > 1) state.bytes -= state.chunks.shift()!.length;
}

/**
 * 세션의 터미널을 연다. 이미 열려 있으면 크기만 맞추고 그대로 쓴다. 동시에 여러 번 불려도 컨테이너와 터미널은 하나만 만든다.
 * 컨테이너를 띄우거나 `.git` 보호를 확인하지 못하면 던지고, 그 사유를 연결된 화면에도 알린다.
 * initialPrompt(#836)는 이 부름이 터미널을 새로 열고 백엔드가 받을 때만 CLI 실행 인자로 넘긴다. 넘겼는지를 돌려준다
 * (이미 열려 있었거나, 다른 부름이 여는 중이었거나, 받지 않는 백엔드면 false)
 */
export async function openSessionTerminal(
  sessionId: string,
  target: TerminalTarget,
  size: { cols?: unknown; rows?: unknown },
  backend: TerminalBackend = terminalBackend(),
  options: { initialPrompt?: string } = {},
): Promise<{ initialPromptUsed: boolean }> {
  const wanted = clampTerminalSize(size);
  const state = stateFor(sessionId);
  // 세션을 다시 열어 샌드박스가 바뀌었으면 옛 터미널은 옛 컨테이너의 것이다. 터미널과 컨테이너만 정리하고,
  // 붙어 있는 화면(구독자)은 그대로 둔다 — 화면은 출력 통로를 먼저 열고 그다음에 "열기"를 보낸다
  if (state.sandboxId && state.sandboxId !== target.sandboxId) {
    closeSessionTerminal(sessionId);
    await backend.remove(state.sandboxId).catch(() => {});
    state.chunks = [];
    state.bytes = 0;
    state.opened = false;
  }
  state.sandboxId = target.sandboxId;
  if (state.terminal) {
    state.size = wanted;
    await state.terminal.resize(wanted);
    state.draft?.resize(wanted);
    state.scrollback?.resize(wanted);
    return { initialPromptUsed: false };
  }
  const current = state;
  if (current.opening) {
    await current.opening;
    return { initialPromptUsed: false };
  }
  const initialPrompt = backend.acceptsInitialPrompt === true ? options.initialPrompt : undefined;
  // 지난 대화는 이 스튜디오에서 이 샌드박스의 터미널을 처음 열 때만 이어 붙인다(스튜디오를 다시 띄웠거나 이어서 작업한 뒤). 첫 요청이 있으면 새 대화다(#872)
  const resumeConversation = backend.acceptsResume === true && initialPrompt === undefined && !current.opened ? target.resumeConversation?.() : undefined;
  current.opening = (async () => {
    emit(current, { kind: 'status', state: 'opening' });
    let refused: string | undefined;
    try {
      if (target.alive && !target.alive()) throw new Error('세션이 멈췄습니다');
      // 띄우기 전 검사(보안 검토). 거절하면 관문도 터미널도 만들지 않고 409로 알린다. 기다림은 열기 약속 안에 있다(동시에 여러 번 불려도 하나만 연다)
      refused = await backend.preflight?.(target);
      if (refused) throw new Error(refused);
      // 관문을 먼저 띄운다. 터미널 안의 CLI는 뜨자마자 훅을 부른다
      const gateway = target.gateway ? await target.gateway() : undefined;
      const place = await backend.prepare(target, gateway);
      // 자리를 준비하는 동안 세션이 멈췄으면 방금 만든 것을 지우고 열지 않는다
      if (target.alive && !target.alive()) {
        await backend.remove(target.sandboxId).catch(() => {});
        throw new Error('세션이 멈췄습니다');
      }
      // 관문에 닿지 못하면 열지 않는다. 관문 없이 열어 주면 그 터미널의 변경은 검증 없이 쌓이고,
      // "닿지 못하게 만들기"가 곧 검증을 끄는 방법이 된다
      if (gateway && !(await backend.reachable(place))) {
        throw new Error(backend.unreachable);
      }
      // 지난 화면(디스크에 남긴 꼬리)을 읽는다. 읽지 못하면 빈 재생으로 시작한다 — 기동을 막지 않는다
      // 앞 터미널을 닫으며 하는 마지막 저장이 끝난 뒤에 읽는다(닫고 바로 다시 열어도 그 화면이 이어진다)
      if (target.scrollback) await settleScrollbackStops();
      const previous = target.scrollback ? await loadScrollbackReplay(target.scrollback.file).catch(() => undefined) : undefined;
      // 띄울 모델을 지금 고른다(#1842). 고른 값만 넘기고 "자동"은 넘기지 않는다
      const chosen = target.resolveModel ? await target.resolveModel(initialPrompt) : undefined;
      const openTarget: TerminalTarget = chosen ? { ...target } : target;
      if (chosen) {
        delete openTarget.model;
        if (chosen.model !== undefined) openTarget.model = chosen.model;
      }
      const terminal = await backend.open(place, {
        id: TERMINAL_ID,
        size: wanted,
        target: openTarget,
        ...(initialPrompt !== undefined ? { initialPrompt } : {}),
        ...(resumeConversation !== undefined ? { resumeConversation } : {}),
      });
      current.terminal = terminal;
      current.opened = true;
      chosen?.opened?.();
      if (initialPrompt !== undefined && !current.cli) current.startPendingSince = Date.now();
      else delete current.startPendingSince;
      // 새 터미널의 시작 창에는 아직 답하지 않았다. 앞 프로세스는 이 터미널의 것을 읽는다(#1873)
      delete current.startAnswered;
      current.foreground = backend.foreground ? () => backend.foreground!(place, terminal) : undefined;
      current.size = wanted;
      current.chunks = [];
      current.bytes = 0;
      // 지난 화면을 재생 맨 앞에 둔다. 이미 붙어 있는 화면에도 보낸다(화면은 열기보다 먼저 구독한다)
      if (previous) {
        remember(current, previous.replay);
        emit(current, { kind: 'data', data: previous.replay.toString('base64') });
      }
      current.scrollback = target.scrollback ? new ScrollbackKeeper({ ...target.scrollback, size: wanted, ...(previous ? { seed: previous.seed } : {}) }) : undefined;
      // 입력창에 쓰다 만 글을 지킨다(ADR-237). 이어 붙이기를 받는 방식(이 컴퓨터)에서 파일을 받았을 때만. 출력을 놓치지 않게 구독보다 먼저 만든다
      const keeper =
        target.draftFile && backend.acceptsResume === true
          ? new DraftKeeper({
              file: target.draftFile,
              seal: draftSealFor(target.draftFile),
              size: wanted,
              resumed: resumeConversation !== undefined,
              write: (data) => {
                // 되살리는 사이에 터미널이 바뀌었으면 쓰지 않는다
                if (current.terminal === terminal) terminal.write(data);
              },
              onLeftover: (text) => {
                if (text === current.draftLeftover) return;
                current.draftLeftover = text;
                notifyAgentsChanged();
              },
            })
          : undefined;
      current.draft = keeper;
      current.draftFile = keeper ? target.draftFile : undefined;
      terminal.onData((chunk) => {
        remember(current, chunk);
        keeper?.feed(chunk);
        current.scrollback?.feed(chunk);
        emit(current, { kind: 'data', data: chunk.toString('base64') });
      });
      terminal.onExit((code) => {
        // 닫고 새로 연 뒤에 옛 프로세스의 종료가 늦게 와도 새 터미널을 지우지 않는다
        if (current.terminal !== terminal) return;
        current.terminal = undefined;
        current.foreground = undefined;
        stopDraft(current);
        stopScrollback(current);
        stopWatching(current);
        setCli(current, false);
        emit(current, { kind: 'exit', code });
      });
      // 저장해 둔 글을 읽는다. CLI가 뜬다는 신호(훅)보다 먼저 끝나야 되살릴 글을 알 수 있다 — 신호는 CLI가 뜬 뒤에야 오므로 이 파일 읽기가 먼저다
      if (keeper) await keeper.start().catch((error: unknown) => console.error('[b-studio] 쓰다 만 글을 읽지 못했습니다', error instanceof Error ? error.message : String(error)));
      // 관문 파일 변조와 훅 없이 뜬 CLI를 감시한다. 찾으면 화면에 경고를 보내고 세션에 알린다(이슈 #695)
      if (backend.watch) {
        const stop = backend.watch(place, terminal, target, (reason) => {
          emit(current, { kind: 'warning', message: reason });
          target.onViolation?.(reason);
        });
        current.watchStop = stop;
        // 실행의 열기와 턴 끝이 감시에 묻는 자리(ADR-219)
        if (stop.watchControl) {
          current.watchControl = stop.watchControl;
          registerWatch(sessionId, stop.watchControl);
        }
      }
      // Command Code는 mod가 불러와져야 훅이 있다. 설정이 mod를 끈 채로 CLI가 도는 경우(검사 뒤에 설정이 바뀌었다, 셸로 쓴 설정)는
      // 신호(session-start)가 오지 않는 것으로만 보인다. 시간 안에 오지 않으면 훅 없이 뜬 것으로 보고 감시가 찾은 위반과 같은 길로 처리한 뒤 터미널을 닫는다
      // Gemini(ADR-242)·OpenCode(ADR-241)도 같다: 설정의 훅·플러그인이 불러와져야 훅이 있다. 믿지 않는 폴더면 Gemini의 설정 훅이 하나도 등록되지 않는다
      if (target.cli === 'commandcode' || target.cli === 'gemini' || target.cli === 'opencode') {
        armModClock(
          sessionId,
          (reason) => {
            // 닫고 새로 연 뒤에 옛 터미널의 시계가 새것을 닫지 않게 한다
            if (current.terminal !== terminal) return;
            emit(current, { kind: 'warning', message: reason });
            target.onViolation?.(reason);
            closeSessionTerminal(sessionId);
          },
          undefined,
          target.cli,
        );
        current.modClockStop = () => disarmModClock(sessionId);
      }
      emit(current, { kind: 'status', state: 'open' });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      emit(current, { kind: 'status', state: 'closed', message });
      if (refused !== undefined && message === refused) throw new StudioError(409, refused);
      throw new StudioError(502, `터미널을 열지 못했습니다: ${message}`);
    } finally {
      current.opening = undefined;
    }
  })();
  await current.opening;
  return { initialPromptUsed: initialPrompt !== undefined };
}

/** 구독하면 최근 출력과 지금 상태를 곧바로 받는다. 돌려준 함수로 구독을 푼다 */
export function subscribeSessionTerminal(sessionId: string, listener: Listener): () => void {
  // 아직 열지 않은 터미널도 구독해 둔다. 뒤따르는 "열기"가 같은 상태를 쓰므로 그 출력을 받는다
  const state = stateFor(sessionId);
  state.listeners.add(listener);
  if (state.chunks.length > 0) listener({ kind: 'data', data: Buffer.concat(state.chunks).toString('base64') });
  // 받는 쪽이 최근 출력을 그 크기로 해석해 화면을 되살릴 수 있게 열린 터미널의 크기를 함께 싣는다
  listener({ kind: 'status', state: state.terminal ? 'open' : state.opening ? 'opening' : 'closed', ...(state.terminal ? { size: { cols: state.size.cols, rows: state.size.rows } } : {}) });
  listener({ kind: 'cli', alive: state.cli });
  return () => unsubscribe(sessionId, state, listener);
}

function setCli(state: TerminalState, alive: boolean): void {
  // 떴거나(답을 받았다) 끝났으면(닫혔다) 더는 시작을 기다리지 않는다
  delete state.startPendingSince;
  if (state.cli === alive) return;
  state.cli = alive;
  emit(state, { kind: 'cli', alive });
  // CLI가 떴다: 저장해 둔 쓰다 만 글을 입력창에 되살린다(Enter는 보내지 않는다). 확신이 없으면 넣지 않고 desk에 보인다
  if (alive) void state.draft?.onCliUp().catch((error: unknown) => console.error('[b-studio] 쓰다 만 글을 되살리지 못했습니다', error instanceof Error ? error.message : String(error)));
  // desk 사이드바의 CLI 표시가 바로 바뀌게 목록 통로(#923)에 알린다
  notifyAgentsChanged();
}

/**
 * 에이전트 CLI가 떴다·끝났다(관문의 세션 시작·끝 훅이 부른다). 터미널이 열려 있지 않으면 떴다는 알림은 받지 않는다 —
 * 닫힌 터미널에 "떠 있음"이 남으면 다음에 연 터미널(셸)에 글이 붙는다
 */
export function noteSessionTerminalCli(sessionId: string, alive: boolean, options: { promptSubmitted?: boolean } = {}): void {
  const state = terminals.get(sessionId);
  if (!state) return;
  setCli(state, alive && state.terminal !== undefined);
  // 사용자가 요청을 보냈다: desk에 보이던 "쓰다 만 글"은 넘어갔다
  if (alive && options.promptSubmitted === true) void clearSessionTerminalDraftLeftover(sessionId);
}

/** 이 프로세스에서 세션 터미널을 연 적이 있으면 그 CLI가 떠 있는지(studio desk 사이드바, #835). 연 적이 없으면 없다 */
export function sessionTerminalPresence(sessionId: string): { cliAlive: boolean; startPendingSince?: number; draft?: string; foreground?: () => HostForeground } | undefined {
  const state = terminals.get(sessionId);
  // 앞 프로세스는 값이 아니라 함수로 싣는다(#1873): 상태는 시작 창으로 보일 때만 부른다(목록 응답마다 세션 수만큼 읽지 않는다). 부를 때 그때의 터미널을 본다
  const foreground = state?.foreground ? () => (state.foreground ? state.foreground() : 'unknown') : undefined;
  return state
    ? {
        cliAlive: state.cli,
        ...(state.startPendingSince !== undefined ? { startPendingSince: state.startPendingSince } : {}),
        ...(state.draftLeftover !== undefined ? { draft: state.draftLeftover } : {}),
        ...(foreground ? { foreground } : {}),
      }
    : undefined;
}

/**
 * 그 세션 터미널의 Claude 입력창이 지금 화면에서 보이고 비어 있는가(정체 재촉의 확인, ADR-239). 화면을 유지하는 터미널(이 컴퓨터 방식의 claude)만 읽을 수 있다 —
 * 터미널이 없거나 화면을 유지하지 않거나(다른 CLI·자체 CLI·컨테이너 방식) 입력창 모양이 보이지 않으면(권한·질문 창) `unknown`이다. 모르면 보내지 않는다
 */
export async function sessionTerminalInputState(sessionId: string): Promise<'empty' | 'typed' | 'unknown'> {
  const keeper = terminals.get(sessionId)?.draft;
  return keeper ? keeper.inputState() : 'unknown';
}

/**
 * desk에 보이는 "쓰다 만 글"을 치운다(사용자가 요청을 보냈다 = 앞의 글은 넘어갔다). 터미널이 닫혀 있어도 파일에서 치운다. 실패해도 던지지 않는다
 */
export async function clearSessionTerminalDraftLeftover(sessionId: string): Promise<void> {
  const state = terminals.get(sessionId);
  if (!state || state.draftLeftover === undefined) return;
  try {
    if (state.draft) {
      await state.draft.clearLeftover();
    } else if (state.draftFile) {
      const data = await readDraftFile(state.draftFile, draftSealFor(state.draftFile));
      delete data.leftover;
      await writeDraftFile(state.draftFile, data, draftSealFor(state.draftFile));
    }
  } catch (error) {
    console.error('[b-studio] 쓰다 만 글을 치우지 못했습니다', error instanceof Error ? error.message : String(error));
  }
  state.draftLeftover = undefined;
  notifyAgentsChanged();
}

/** 터미널 안에 에이전트 CLI가 떠 있는가. 열린 적 없는 세션이면 없다(거짓) */
export function sessionTerminalCliAlive(sessionId: string): boolean {
  return terminals.get(sessionId)?.cli ?? false;
}

/**
 * 터미널 패널의 경고 줄에 한 줄 보낸다(그 세션의 터미널이 화면에 열려 있을 때만). 감시가 찾은 위반과 같은 길이다.
 * 정체 알림처럼 세션 쪽에서 보내는 경고에 쓴다. 다시 연결한 화면에는 되풀이하지 않는다(마지막 경고를 저장하지 않는다)
 */
export function warnSessionTerminal(sessionId: string, message: string): void {
  const state = terminals.get(sessionId);
  if (!state) return;
  emit(state, { kind: 'warning', message });
}

function unsubscribe(sessionId: string, state: TerminalState, listener: Listener): void {
  state.listeners.delete(listener);
  // 열린 적 없는 빈 자리만 치운다. 열린 터미널은 화면이 닫혀도 살아 있다
  if (state.listeners.size === 0 && !state.terminal && !state.opening && state.chunks.length === 0 && terminals.get(sessionId) === state) terminals.delete(sessionId);
}

export function writeSessionTerminal(sessionId: string, data: string): void {
  if (Buffer.byteLength(data, 'utf8') > MAX_TERMINAL_INPUT) throw new StudioError(413, '터미널 입력이 너무 깁니다');
  const terminal = terminals.get(sessionId)?.terminal;
  if (!terminal) throw new StudioError(409, '터미널이 열려 있지 않습니다');
  terminal.write(data);
}

/** 시작 창 키 사이의 간격(스크립트 keys와 같다). 테스트가 줄인다 */
const START_KEY_GAP_MS = 80;
const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

/** 시작 창 키를 보내지 않은 까닭. 앞 키를 보낸 뒤 멈췄으면 몇 개를 보냈는지 덧붙인다 */
function startKeyRefusal(reason: string, sent: number): StudioError {
  return new StudioError(409, sent > 0 ? `${reason} (앞의 키 ${sent}개는 보냈습니다)` : reason);
}

/**
 * CLI 시작 창(폴더 신뢰 등)에 스크립트가 키를 보낸다(#1873). **여는 쪽(허용 목록)**이다: CLI가 떠 있지 않은 터미널에는 원래 아무것도 보내지 않는데,
 * 아래를 모두 확인한 때에만 연다. 모르면 보내지 않는다(409).
 *  1. 키 묶음: 옮기는 키와 답하는 키 하나(맨 끝)만(startKeysProblem). 글은 받지 않는다
 *  2. 상태와 같은 시작 창 판정(startScreenPending): 첫 요청을 넘겨 연 터미널에서 CLI가 시작 훅을 보내지 않은 채 정해진 시간이 지났다
 *  3. 이 시작 창에 아직 답하지 않았다(startAnswered). 답한 뒤 CLI가 끝나는 동안 보낸 키가 셸에 쌓이지 않게 한다
 *  4. 터미널의 앞(전경) 프로세스가 우리 설정으로 뜬 CLI다(backend.foreground가 cli). 2만으로는 CLI가 끝나 셸로 떨어진 것을 가르지 못한다
 * 2~4는 키마다 다시 보고, 확인과 쓰기 사이에 기다리지 않는다(같은 동기 구간). 그래도 확인한 순간과 CLI가 키를 읽는 순간 사이에
 * CLI가 끝나면 그 키는 셸이 읽는다 — 이 틈은 막지 못한다(답하는 키는 하나뿐이라 셸에서 명령을 실행하지는 못한다, ADR에 적었다)
 */
export async function writeStartScreenKeys(sessionId: string, keys: readonly string[], options: { gapMs?: number; now?: () => number } = {}): Promise<{ sent: number }> {
  const problem = startKeysProblem(keys);
  if (problem) throw new StudioError(400, problem);
  const gapMs = options.gapMs ?? START_KEY_GAP_MS;
  const now = options.now ?? Date.now;
  for (let at = 0; at < keys.length; at++) {
    if (at > 0) await sleep(gapMs);
    const state = terminals.get(sessionId);
    const terminal = state?.terminal;
    if (!state || !terminal) throw startKeyRefusal('터미널이 열려 있지 않습니다', at);
    if (state.cli) throw startKeyRefusal('CLI가 떠 있습니다. 시작 창이 아니라 보통 키 보내기로 답하세요', at);
    if (!startScreenPending({ cliAlive: state.cli, ...(state.startPendingSince !== undefined ? { startPendingSince: state.startPendingSince } : {}) }, now())) {
      throw startKeyRefusal('CLI 시작 창을 기다리는 터미널이 아닙니다(첫 요청으로 연 터미널이 아니거나, 아직 CLI가 뜨는 중입니다)', at);
    }
    if (state.startAnswered) throw startKeyRefusal('이 시작 창에는 이미 답하는 키를 보냈습니다. 다음 창은 그 칸에서 직접 답하세요', at);
    const foreground = state.foreground?.() ?? 'unknown';
    if (foreground !== 'cli') {
      throw startKeyRefusal(
        foreground === 'shell'
          ? '터미널 앞에 셸이 있습니다(CLI가 끝났거나 셸이 CLI를 작업으로 띄우지 않았습니다). 키가 명령으로 실행될 수 있어 보내지 않습니다'
          : '터미널 앞에 무엇이 떠 있는지 확인하지 못했습니다. 키가 셸에 들어갈 수 있어 보내지 않습니다',
        at,
      );
    }
    // 확인과 쓰기 사이에 기다리지 않는다. 답하는 키는 쓰기 전에 표시한다(쓰다 던져도 다시 보내지 않게)
    const key = keys[at]!;
    if (isStartAnswerKey(key)) state.startAnswered = true;
    terminal.write(key);
  }
  return { sent: keys.length };
}

/**
 * 터미널 안의 CLI에 하던 일을 멈추라고 알린다(Esc). 화면에서 실행을 취소했을 때 쓴다.
 * 터미널이 없으면 아무 일도 하지 않는다. CLI가 아니라 셸이 떠 있으면 Esc는 아무 일도 하지 않는다
 */
export function interruptSessionTerminal(sessionId: string): void {
  terminals.get(sessionId)?.terminal?.write('\x1b');
}

export async function resizeSessionTerminal(sessionId: string, size: { cols?: unknown; rows?: unknown }): Promise<void> {
  const state = terminals.get(sessionId);
  if (!state?.terminal) return;
  state.size = clampTerminalSize(size);
  await state.terminal.resize(state.size);
  state.draft?.resize(state.size);
  state.scrollback?.resize(state.size);
}

/** 쓰다 만 글 지킴이를 멈춘다(마지막으로 한 번 저장한다). 터미널이 닫히거나 끝날 때 부른다. 여러 번 불려도 안전하다 */
function stopDraft(state: TerminalState): void {
  const keeper = state.draft;
  state.draft = undefined;
  if (!keeper) return;
  // 닫는 쓰기가 끝나기를 기다리는 길은 settleDraftStops다(disposeSessionTerminal·세션 지우기가 부른다)
  void keeper.stop().catch((error: unknown) => console.error('[b-studio] 쓰다 만 글을 저장하지 못했습니다', error instanceof Error ? error.message : String(error)));
}

/** 화면 꼬리 저장을 멈춘다(바뀐 것이 있으면 마지막으로 한 번 저장한다). 터미널이 닫히거나 끝날 때 부른다. 여러 번 불려도 안전하다 */
function stopScrollback(state: TerminalState): void {
  const keeper = state.scrollback;
  state.scrollback = undefined;
  // 닫는 쓰기가 끝나기를 기다리는 길은 settleScrollbackStops다(disposeSessionTerminal·세션 지우기가 부른다)
  void keeper?.stop();
}

/** 열려 있는 터미널의 감시를 멈춘다. 여러 번 불려도 안전하다(멈춤 함수를 한 번만 부른다) */
function stopWatching(state: TerminalState): void {
  // mod 신호를 기다리는 시계도 같이 푼다(터미널이 닫히거나 끝나면 기다릴 것이 없다)
  const stopClock = state.modClockStop;
  state.modClockStop = undefined;
  stopClock?.();
  const stop = state.watchStop;
  state.watchStop = undefined;
  // 멈춘 감시는 묻지 않는다(세션이 터미널 없이 남아도 옛 감시의 상태가 판정에 남지 않게 한다)
  if (state.watchControl) unregisterWatch(state.watchControl);
  state.watchControl = undefined;
  if (!stop) return;
  try {
    stop();
  } catch {
    // 감시를 멈추지 못해도 터미널 정리를 막지 않는다
  }
}

/**
 * 터미널만 닫는다. 컨테이너는 남는다(다시 열면 바로 붙는다).
 * 이 세션의 모델 프록시 토큰도 거둔다(ADR-247): 터미널이 닫힌 뒤 컨테이너에 남은 프로세스가 모델을 계속 부르지 못한다. 터미널을 다시 열면 새 토큰이 관문 폴더에 쓰인다.
 * 터미널이 없어도 거둔다(열기가 실패했거나 이미 닫혔어도 남은 토큰이 없게 한다)
 */
export function closeSessionTerminal(sessionId: string): void {
  revokeModelProxyToken(sessionId);
  const state = terminals.get(sessionId);
  if (!state?.terminal) return;
  const terminal = state.terminal;
  state.terminal = undefined;
  state.foreground = undefined;
  stopDraft(state);
  stopWatching(state);
  stopScrollback(state);
  terminal.close();
  setCli(state, false);
  emit(state, { kind: 'status', state: 'closed' });
}

/** 세션이 멈출 때 부른다. 터미널을 닫고 컨테이너를 지운다. 열린 적이 없어도 컨테이너가 남아 있을 수 있어 지우기는 늘 한다 */
export async function disposeSessionTerminal(sessionId: string, sandboxId: string, backend: TerminalBackend = terminalBackend()): Promise<void> {
  // 열고 있는 중이면 끝나기를 기다린 뒤에 닫는다. 기다리지 않으면 지운 뒤에 컨테이너와 터미널이 생긴다
  await terminals.get(sessionId)?.opening?.catch(() => {});
  // 터미널이 없어도 감시가 남아 있으면 멈춘다(감시를 멈추지 않고 남기는 길이 없게 한다)
  const state = terminals.get(sessionId);
  if (state) stopWatching(state);
  closeSessionTerminal(sessionId);
  terminals.delete(sessionId);
  // 쓰다 만 글의 마지막 저장이 끝난 뒤에 돌려준다(그 뒤에 세션 폴더가 지워질 수 있다)
  await settleDraftStops();
  await settleScrollbackStops();
  await backend.remove(sandboxId).catch(() => {});
}
