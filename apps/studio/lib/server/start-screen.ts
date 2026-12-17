/**
 * CLI 시작 창(폴더 신뢰 등) 판정과, 그 창에 스크립트가 보내도 되는 키(#966, #1873).
 *
 * 판정은 한 곳에 둔다: 상태(`/api/agents`의 terminal, agents-overview의 terminalStatusOf)와 시작 창 키 보내기(session-terminal의 writeStartScreenKeys)가
 * 같은 `startScreenPending`을 부른다. 같은 화면을 두 규칙으로 읽으면 상태는 "답하세요"라고 하는데 보내기는 "CLI가 없다"고 거절한다(#1873).
 *
 * 부르는 자리마다 막는 쪽인지 여는 쪽인지:
 *  - terminalStatusOf: 표시다(막지도 열지도 않는다). 참이면 "입력 필요 · 시작 창에 답하세요"를 싣는다. 다만 같은 앞 프로세스 판정이
 *    **셸이라고 확인하면** CLI가 떠 있지 않다고만 알린다(시작 창에서 CLI가 끝났다). 모르면 끝났다고 단정하지 않고 알림을 그대로 둔다
 *  - writeStartScreenKeys: **여는 쪽(허용 목록)**. 참은 필요 조건일 뿐이다 — 셸에 키가 들어가지 않는다는 근거는 이것이 아니라
 *    터미널의 앞(전경) 프로세스가 우리 설정으로 뜬 CLI라는 확인(`hostForeground`)이다. 이 판정은 "CLI가 시작 훅을 보내지 않았다"만 보므로
 *    CLI가 시작 창에서 끝나 셸로 떨어진 뒤에도 참으로 남는다(훅이 오지 않는다). 그래서 혼자서는 열지 않는다
 */

/** 첫 요청을 넘긴 뒤 이만큼 지나도 CLI가 뜨지 않으면 시작 창에서 멈춘 것으로 본다(#966). 보통은 몇 초 안에 뜬다 */
export const START_PENDING_MS = 8_000;
export const START_PENDING_MESSAGE = '그 칸에서 폴더 신뢰 등 CLI 시작 창에 답하세요';

/** 판정에 쓰는 터미널의 사정(session-terminal의 sessionTerminalPresence와 같은 이름) */
export interface StartScreenPresence {
  cliAlive: boolean;
  /** 첫 요청을 CLI 실행 인자로 넘겨 연 시각(ms). CLI가 떴다고 알려 오거나 터미널이 닫히면 없다 */
  startPendingSince?: number;
}

/** CLI가 시작 창에서 사람을 기다린다고 **보는가**: 첫 요청을 넘겨 연 터미널에서 CLI가 시작 훅을 보내지 않은 채 정해진 시간이 지났다 */
export function startScreenPending(presence: StartScreenPresence, now: number): boolean {
  return !presence.cliAlive && presence.startPendingSince !== undefined && now - presence.startPendingSince >= START_PENDING_MS;
}

/** 옮기는 키: 선택을 옮길 뿐 고르지 않는다. 셸에 들어가도 명령을 실행하지 않는다(위·아래는 명령 기록을 불러오기만 한다) */
const MOVE_KEYS: ReadonlyMap<string, string> = new Map([
  ['\x1b[A', 'up'],
  ['\x1b[B', 'down'],
  ['\x1b[C', 'right'],
  ['\x1b[D', 'left'],
  ['\t', 'tab'],
  ['\x1b[Z', 'shift-tab'],
]);

/** 답하는 키: 고르거나 창을 닫는다(Enter, Esc, 번호 1~9). 셸에서 Enter는 입력줄을 실행한다 */
const ANSWER_KEYS: ReadonlyMap<string, string> = new Map([['\r', 'enter'], ['\x1b', 'esc'], ...[...'123456789'].map((digit): [string, string] => [digit, digit])]);

/** 한 번에 보내는 키 수의 상한(옮기는 키 여럿 + 답하는 키 하나) */
export const MAX_START_KEYS = 16;

/**
 * 시작 창에 보낼 키 묶음이 받을 만한가. 안 되면 까닭을 돌려준다(여는 쪽이라 좁게: 표에 없는 바이트는 모두 거절한다).
 * - 옮기는 키와 답하는 키만 받는다. 글자·Ctrl 키·붙여넣기는 받지 않는다(셸에 들어가면 명령이 될 수 있는 글을 만들 수 있다)
 * - 답하는 키는 하나만, 맨 끝에만 둔다. 답하면 CLI가 다음으로 넘어가거나 끝나 셸로 떨어질 수 있는데, 그 뒤에 이어 보낸 키가
 *   셸에 쌓이면(위 → Enter) 지난 명령을 다시 실행한다
 */
export function startKeysProblem(keys: readonly string[]): string | undefined {
  if (keys.length === 0) return '보낼 키가 없습니다';
  if (keys.length > MAX_START_KEYS) return `시작 창에는 한 번에 키를 ${MAX_START_KEYS}개까지만 보냅니다`;
  for (let at = 0; at < keys.length; at++) {
    const key = keys[at]!;
    if (MOVE_KEYS.has(key)) continue;
    if (!ANSWER_KEYS.has(key)) return '시작 창에는 방향키·Tab·Enter·Esc·숫자 1~9만 보냅니다';
    if (at !== keys.length - 1) return '시작 창에는 Enter·Esc·숫자 같은 답하는 키를 맨 끝에 하나만 보냅니다';
  }
  return undefined;
}

/** 답하는 키인가(보낸 뒤에는 이 시작 창에 더 보내지 않는다) */
export function isStartAnswerKey(key: string): boolean {
  return ANSWER_KEYS.has(key);
}
