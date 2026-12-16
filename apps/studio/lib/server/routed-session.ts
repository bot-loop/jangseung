/**
 * 규칙으로 고른 AI로 새 세션을 만들고 첫 요청을 보낸다(#822). 플릿(fleets.ts)과 같은 순서다: 세션을 만들고 → 요청을 보낸다.
 * 세션은 사람이 만든 일반 세션처럼 샌드박스를 지연 기동한다(첫 만들기 요청이 켠다).
 * 고른 AI의 CLI 터미널을 열고(#836, 채팅식 실행은 없다 — ADR-221), 첫 요청을 CLI 실행 인자로 넘긴다. 키 입력(붙여 넣기 + Enter)으로
 * 넣지 않는다: CLI가 시작하며 묻는 창(폴더 신뢰, 훅 신뢰, 업데이트)이 뜨면 그 글과 Enter가 사람 대신 그 창의 답이 된다.
 * 게이트·체크포인트는 터미널 실행의 관문이 그대로 맡는다.
 */
import type { RuleIntent } from '../backend-rules';
import type { SessionMode, SessionSnapshot, StudioEvent } from '../studio-events';
import { terminalPasteText } from '../terminal';
import { chooseBackend, chooseDirect, type BackendFilter, type RoutingDecision } from './backend-rules';
import { assertDesignApprovedForRequest } from './design-pipeline';
import { StudioError } from './errors';
import { newSessionModel } from './new-session';
import { findProject } from './projects';
import { openSessionTerminal, sessionTerminalMode, type TerminalMode } from './session-terminal';
import { commandCodeTerminalReason, geminiTerminalReason, openCodeTerminalReason, terminalClosedMessage } from './terminal-allowed';
import { createSession, sessionTerminalAllowed, sessionTerminalTarget, setTerminalCheckChanges, subscribe } from './sessions';

export interface RoutedTerminal {
  opened: true;
  /** 첫 요청을 CLI 실행 인자로 넘겼는가. 터미널이 이미 열려 있었거나 넘기지 못하는 방식이면 false이고 pasteError에 까닭이 있다 */
  pasted: boolean;
  /** 넘기지 못했거나, 넘겼지만 정해진 시간 안에 실행이 시작되지 않은 까닭. 사람이 그 터미널에서 이어 간다 */
  pasteError?: string;
}

export interface RoutedSession {
  session: SessionSnapshot;
  routing: RoutingDecision;
  /** 세션은 만들었는데 터미널로 보내지 못한 까닭. 이때 terminal은 없다 */
  sendError?: string;
  /** 터미널로 보냈을 때 있다(#836) */
  terminal?: RoutedTerminal;
}

/** 터미널로 보낼 때 쓰는 것들. 테스트가 바꿔 끼운다 */
export interface RoutedTerminalDeps {
  /** 세션 터미널을 쓸 수 있는 설정인가(실험 기능 + 개인 PC 모드) */
  allowed: () => boolean;
  mode: () => TerminalMode;
  /** 터미널을 열고 첫 요청을 CLI 실행 인자로 넘긴다. 키 입력 자리는 일부러 두지 않는다 */
  driver: {
    open: (sessionId: string, initialPrompt: string) => Promise<{ initialPromptUsed: boolean }>;
  };
  subscribe: (sessionId: string, listener: (event: StudioEvent) => void) => () => void;
  /**
   * 넘긴 요청이 실행으로 이어지기를 기다리는 상한. 넘으면 기다리지 않고 안내와 함께 돌려준다 — CLI가 시작하며 묻는 창(폴더 신뢰 등)에
   * 사람이 답하면 그 뒤에 이어진다. 응답을 오래 붙잡지 않게 짧게 둔다
   */
  startTimeoutMs: number;
  pollMs: number;
  sleep: (ms: number) => Promise<void>;
}

const defaultTerminalDeps: RoutedTerminalDeps = {
  allowed: () => sessionTerminalAllowed(),
  mode: () => sessionTerminalMode(),
  // 작업 카드 레인(terminal-lane)과 같은 크기로 연다. 화면이 붙으면 그 화면의 크기로 다시 맞춘다
  driver: {
    open: (sessionId, initialPrompt) => openSessionTerminal(sessionId, sessionTerminalTarget(sessionId), { cols: 120, rows: 32 }, undefined, { initialPrompt }),
  },
  subscribe: (sessionId, listener) => subscribe(sessionId, listener),
  startTimeoutMs: 10_000,
  pollMs: 250,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
};

/**
 * 터미널에서 띄울 수 있는 AI. 터미널 CLI는 세션 백엔드로 정해진다: 이 컴퓨터 방식이면 Claude Code·Codex·API(자체 CLI), 컨테이너 방식이면 Claude Code·Codex(API는 안 된다)다.
 * Command Code·OpenCode·Gemini는 이 컴퓨터 방식이고 실험 기능 스위치가 켜졌을 때만이다.
 * 그 밖의 백엔드로 세션을 만들면 터미널에는 claude가 떠서 고른 AI와 달라지므로 거른다
 */
function terminalBackends(mode: TerminalMode): BackendFilter {
  return (backend) => {
    if (backend === 'claude-code') return undefined;
    if (backend === 'codex') return undefined;
    // API(자체 CLI)는 이 컴퓨터 방식만(ADR-245): 컨테이너에서는 모델 키를 에이전트가 읽을 수 있는 자리에 둘 수밖에 없다
    if (backend === 'api') return mode === 'host' ? undefined : '컨테이너 방식 터미널은 API 모드(자체 CLI)를 띄우지 않습니다. Claude Code나 Codex를 고르세요';
    // Command Code(실험): 터미널을 여는 쪽과 같은 판정을 쓴다. 여기서만 따로 거르면 열 수 있는 세션을 만들지 못한다
    if (backend === 'commandcode') return commandCodeTerminalReason(mode);
    // OpenCode(실험, ADR-241)·Gemini(실험, ADR-242): 같은 판정
    if (backend === 'opencode') return openCodeTerminalReason(mode);
    if (backend === 'gemini') return geminiTerminalReason(mode);
    return '터미널에서 띄울 수 없는 AI입니다(Claude Code·Codex·Command Code·OpenCode·Gemini·API만)';
  };
}

export async function startRoutedSession(
  input: {
    projectId: string;
    user: string;
    workspace: 'copy' | 'local';
    request: string;
    intent: RuleIntent;
    direct?: { backend: string; model?: string; accountId?: string };
    terminal?: true;
    /** 첫 요청의 검증에서 확인 선언의 변경을 받아들인다(#916, ADR-164). 만들기 요청에서만 뜻이 있다 */
    allowCheckChanges?: boolean;
  },
  terminalOverrides?: Partial<RoutedTerminalDeps>,
): Promise<RoutedSession> {
  const request = input.request.trim();
  if (!request) throw new StudioError(400, '요청 내용을 입력하세요');
  // 첫 요청은 세션 터미널로만 보낸다(ADR-221). 채팅식으로 돌아가지 않고, 세션을 만들기 전에 거절한다
  if (!input.terminal) throw new StudioError(400, '첫 요청은 세션 터미널로만 보냅니다(terminal: true를 함께 보내세요). 채팅식 실행은 지원하지 않습니다');
  const terminalDeps = { ...defaultTerminalDeps, ...terminalOverrides };
  if (!terminalDeps.allowed()) throw new StudioError(400, `터미널로 보낼 수 없는 서버입니다. ${terminalClosedMessage()}`);
  const project = await findProject(input.projectId);
  if (!project) throw new StudioError(404, '프로젝트를 찾을 수 없습니다');
  const only = terminalBackends(terminalDeps.mode());
  // 직접 고른 AI(#827)는 규칙을 건너뛴다. 그 AI를 쓸 수 없으면 세션을 만들기 전에 거절한다
  const routing = input.direct
    ? await chooseDirect({ ...input.direct, request, intent: input.intent, cwd: project.root, only })
    : await chooseBackend({ request, intent: input.intent, cwd: project.root, only });
  const backend = routing.backend as SessionMode;
  const { modelId, effort } = await newSessionModel(input.projectId, backend, routing.model);
  // 고른 계정(#885)으로 세션을 만든다. 터미널과 러너가 그 계정의 설정 폴더로 CLI를 띄운다
  const session = await createSession(input.projectId, input.user, input.workspace, {
    modelId,
    effort,
    backend,
    boot: 'on-demand',
    ...(routing.accountId ? { accountId: routing.accountId } : {}),
  });
  try {
    // 대화 창에서 보낸 요청과 같은 조건이다(messages 라우트). 설계 승인은 만들기 요청만 본다
    if (input.intent === 'build') await assertDesignApprovedForRequest(session.id, request);
    const allowCheckChanges = input.allowCheckChanges === true && input.intent === 'build';
    // 터미널의 첫 요청은 CLI가 훅으로 알려 온다. 그 실행이 가져가게 터미널을 열기 전에 켜 둔다
    if (allowCheckChanges) setTerminalCheckChanges(session.id, true);
    let terminal: RoutedTerminal | undefined;
    try {
      terminal = await openWithFirstRequest(session.id, request, input.intent, terminalDeps);
    } finally {
      // 넘겼는데 상한 안에 시작되지 않은 때(CLI가 묻는 창에 답하면 그 첫 요청이 이어진다)만 남긴다. 그 밖(열기 실패·넘기지 못함·시작됨)은 지운다(#1848):
      // 남겨 두면 사람이 그 터미널에 직접 넣는 다른 요청이 허용을 가져간다. 시작된 실행이 가져갔으면 이미 지워져 있고, 읽기만으로 시작했으면 가져가지 않아 남아 있다
      if (allowCheckChanges && !(terminal?.pasted === true && terminal.pasteError !== undefined)) disarmCheckChanges(session.id);
    }
    return { session, routing, terminal };
  } catch (error) {
    // 세션은 이미 만들어졌다. 지우지 않고 돌려줘 화면이 그 세션을 열고 까닭을 보이게 한다
    return { session, routing, sendError: error instanceof Error ? error.message : String(error) };
  }
}

/** 만들기에서 세운 확인 선언 변경 허용을 지운다. 세션이 그 사이 사라졌으면 지울 것이 없다(던지지 않는다: 열기의 실패 글을 가리지 않게) */
function disarmCheckChanges(sessionId: string): void {
  try {
    setTerminalCheckChanges(sessionId, false);
  } catch (error) {
    console.warn(`[b-studio] 첫 요청과 함께 만든 세션 ${sessionId}의 확인 선언 변경 허용을 지우지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
  }
}

/**
 * 터미널을 열며 첫 요청을 CLI 실행 인자로 넘기고, 그 요청의 실행이 시작되기를 잠깐 기다린다. 새 세션이라 앞선 실행이 없으므로
 * 시작된 터미널 실행은 이 요청의 것이다. 구독을 먼저 걸어 열자마자 시작된 실행도 놓치지 않는다
 */
async function openWithFirstRequest(sessionId: string, request: string, intent: RuleIntent, deps: RoutedTerminalDeps): Promise<RoutedTerminal> {
  const text = terminalPasteText(request, { readOnly: intent === 'ask' });
  if (!text) throw new StudioError(400, '요청 내용을 입력하세요');
  let started = false;
  const unsubscribe = deps.subscribe(sessionId, (event) => {
    if (event.type === 'run_started' && event.via === 'terminal') started = true;
  });
  try {
    const { initialPromptUsed } = await deps.driver.open(sessionId, text);
    if (!initialPromptUsed) {
      return { opened: true, pasted: false, pasteError: '터미널이 이미 열려 있었거나 다른 부름이 여는 중이어서 첫 요청을 넘기지 못했습니다. 그 터미널에서 요청을 직접 넣으세요' };
    }
    if (!(await waitUntil(deps, deps.startTimeoutMs, () => started))) {
      return {
        opened: true,
        pasted: true,
        pasteError: `요청을 CLI에 넘겼지만 ${Math.round(deps.startTimeoutMs / 1000)}초 안에 실행이 시작되지 않았습니다. CLI가 시작할 때 묻는 창(폴더 신뢰 등)이 떠 있으면 그 터미널에서 답하세요. 답하면 요청이 이어집니다`,
      };
    }
    return { opened: true, pasted: true };
  } finally {
    unsubscribe();
  }
}

async function waitUntil(deps: Pick<RoutedTerminalDeps, 'pollMs' | 'sleep'>, timeoutMs: number, ready: () => boolean): Promise<boolean> {
  const started = Date.now();
  for (;;) {
    if (ready()) return true;
    if (Date.now() - started >= timeoutMs) return false;
    await deps.sleep(deps.pollMs);
  }
}
