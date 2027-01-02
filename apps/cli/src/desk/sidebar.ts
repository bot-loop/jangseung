/**
 * desk 사이드바(#887): 스페이스(프로젝트) 목록이 중심이다. 스페이스마다 소속 세션 가운데 가장 급한 상태를 점 하나로 보이고,
 * 고른 세션이 든 스페이스 아래에만 그 세션들을 한 줄씩 짧게 편다(끝난 지 7일이 지난 것은 한 줄로 접는다). 세션의 자세한 내용(지금 하는 일, 서브에이전트, 게이트, 토큰)은 스페이스 화면의 카드에 있다
 */
import { agentLine } from './agent-line';
import { cleanText, fit, fitAnsi, stringWidth } from './screen';
import { fg, RESET, DEFAULT_THEME, type ColorToken, type Theme } from './theme';
import type { DeskAgent, DeskItem, DeskUsage } from './types';
import { statusColor, statusMark } from './widgets';

export type Tone = 'warn' | 'busy' | 'ok' | 'fail' | 'muted';

export interface StatusBadge {
  label: string;
  tone: Tone;
  /** 같은 급함 안에서 종류를 가르는 색(답 기다림은 보라, 입력 필요는 청록, #921). 없으면 tone의 색 */
  color?: ColorToken;
}

export interface SidebarRow {
  /** 색이 섞인 줄. 보이는 폭은 정확히 사이드바 폭이다 */
  text: string;
  /** 고른 세션의 줄이면 true(바탕색으로 그린다) */
  selected: boolean;
  /** 세션 줄(과 그 아래 서브에이전트 줄)이면 그 세션의 순서(deskSessions 순서). 사이드바를 내릴 때와 마우스로 누를 때 쓴다 */
  item?: number;
  /** 서브에이전트 줄이면 그 서브에이전트 id(DeskAgent.id). 고르고 Enter하면 활동 기록으로 간다 */
  agent?: string;
  /** 스페이스 줄이면 그 스페이스 이름. 누르면 그 스페이스 화면을 연다 */
  space?: string;
  /** 「지난 세션 N개」 줄이면 그 스페이스 이름(#1980). 누르면 펴고 접는다 */
  past?: string;
  /** "+ 폴더 열기" 줄(#916). 누르면 폴더 열기 화면을 연다 */
  action?: 'folder';
}

/** 세션 하나의 자세한 줄에 붙일 색(카드가 쓴다) */
export interface DetailLine {
  text: string;
  tones: Array<{ text: string; tone: Tone }>;
}

/** 자세한 줄에 올리는 서브에이전트 수의 상한 */
const SUBAGENT_LINES = 6;
const AGENT_STATE: Record<DeskAgent['state'], { label: string; tone: Tone }> = {
  working: { label: '작업 중', tone: 'busy' },
  done: { label: '끝남', tone: 'ok' },
  idle: { label: '대기', tone: 'muted' },
};

export function totalTokens(usage: DeskUsage): number {
  return usage.inputTokens + usage.outputTokens + usage.cacheReadTokens + usage.cacheWriteTokens;
}

/** 한 줄에 맞는 토큰 수: 950, 5.1천, 1.2만, 2.5억 */
export function compactTokens(value: number): string {
  const one = (n: number) => (Math.floor(n * 10) / 10).toFixed(1).replace(/\.0$/, '');
  if (value < 1_000) return String(value);
  if (value < 10_000) return `${one(value / 1_000)}천`;
  if (value < 100_000_000) return `${one(value / 10_000)}만`;
  return `${one(value / 100_000_000)}억`;
}

/** 고른 카드에 펼치는 줄: 서브에이전트마다 한 줄(여섯까지), 그리고 할 수 있는 범위 두 줄(#843) */
export function detailLines(item: DeskItem): DetailLine[] {
  const lines: DetailLine[] = [];
  const subagents = (item.agents ?? []).filter((agent) => agent.kind === 'subagent');
  for (const agent of subagents.slice(0, SUBAGENT_LINES)) {
    const state = AGENT_STATE[agent.state];
    // 텔레메트리가 없으면 토큰은 0으로 온다. 모르는 것을 "토큰 0"으로 적지 않는다(#944)
    const tokens = totalTokens(agent.tokens);
    // 서버가 모른다고 한 토큰(tokensUnknown, #953)은 값이 와도 적지 않는다
    const parts = [
      ...(agent.tool ? [toolLineLabel(agent.tool)] : []),
      ...(tokens > 0 && !agent.tokensUnknown ? [`토큰 ${tokens.toLocaleString('ko-KR')}`] : []),
      ...(agent.activity ? [agent.activity] : []),
      // 끝난 서브에이전트가 남긴 마지막 답(#953)
      ...(agent.result ? [`결과 ${agent.result.replace(/\s+/g, ' ').trim()}`] : []),
    ];
    lines.push({ text: `↳ ${subagentName(agent)} ${state.label}${parts.length ? ` · ${parts.join(' · ')}` : ''}`, tones: [{ text: state.label, tone: state.tone }] });
  }
  if (subagents.length > SUBAGENT_LINES) lines.push({ text: `↳ 외 ${subagents.length - SUBAGENT_LINES}개`, tones: [] });
  const capabilities = item.capabilities;
  if (capabilities) {
    // 무엇을 뜻하는지 사람이 읽는 말로 적는다(#944, #956): 쓸 수 있는 곳, 쓰는 도구, 무엇이 지키는지
    // 도구는 CLI 기본이면 적지 않는다(따로 정한 것이 없다는 뜻). 좁은 카드에서 잘리지 않게 짧게 쓴다
    const tools = capabilities.tools === 'cli-default' ? '' : ` · 도구 ${capabilities.tools.join(', ')}`;
    lines.push({ text: `쓸 수 있는 곳 ${capabilities.writeScope}${tools}`, tones: [] });
    lines.push({ text: `지키는 것 ${PERMISSION_WORDS[capabilities.permission] ?? capabilities.permission}`, tones: [] });
  }
  return lines;
}

/** 서버가 주는 범위 문구를 사람이 읽는 말로(#956). 모르는 문구는 그대로 둔다 */
const PERMISSION_WORDS: Record<string, string> = {
  'CLI 권한 확인 + 쓰기 직전 관문 + 턴 끝 게이트': '쓰기 전 검사 · 끝나면 검증',
  'jangseung 실행 정책 + 게이트': '실행 정책 · 끝나면 검증',
};

/** 서브에이전트를 부르는 말: 종류와 맡긴 일(#921). 옛 서버는 이름만 준다 */
/** CLI 도구 이름을 우리말로. 모르는 도구(MCP 등)는 그대로 둔다 */
const TOOL_LABEL: Record<string, string> = {
  Edit: '편집',
  MultiEdit: '편집',
  NotebookEdit: '편집',
  apply_patch: '편집',
  Write: '쓰기',
  Read: '읽기',
  Bash: '실행',
  shell: '실행',
  exec_command: '실행',
  Grep: '찾기',
  Glob: '찾기',
  WebFetch: '웹',
  WebSearch: '웹',
  Agent: '맡김',
  Task: '맡김',
  TodoWrite: '할 일',
  TaskCreate: '할 일',
  TaskUpdate: '할 일',
};

export function toolLabel(tool: string): string {
  // 도구 이름은 CLI가 보낸 글이다. 표에 직접 적은 이름만 바꾼다(`constructor`처럼 객체가 물려받은 이름은 글자 그대로 둔다)
  return Object.hasOwn(TOOL_LABEL, tool) ? TOOL_LABEL[tool]! : tool;
}

/** 서브에이전트의 "도구 대상" 한 줄(예: "Grep updateOrder")에서 첫 낱말인 도구 이름만 우리말로 바꾼다 */
export function toolLineLabel(line: string): string {
  const space = line.indexOf(' ');
  const tool = space < 0 ? line : line.slice(0, space);
  return `${toolLabel(tool)}${space < 0 ? '' : line.slice(space)}`;
}

/**
 * CLI에 들어 있는 서브에이전트 종류의 한국어 이름. 사람이 만든 종류는 알 수 없으니 원래 이름 그대로 둔다.
 * Map으로 둔다: 종류 이름은 CLI가 보낸 글이라 객체의 물려받은 키(`__proto__` 등)와 맞으면 안 된다
 */
const SUBAGENT_TYPE_LABEL = new Map<string, string>([
  ['Explore', '탐색'],
  ['Plan', '계획'],
  ['general-purpose', '범용'],
  ['statusline-setup', '상태 줄 설정'],
  ['output-style-setup', '출력 방식 설정'],
]);

/** 서브에이전트 종류의 화면 이름. 아는 종류는 한국어, 그 밖에는 받은 이름 그대로 */
export function subagentTypeLabel(type: string): string {
  return SUBAGENT_TYPE_LABEL.get(type) ?? type;
}

export function subagentName(agent: DeskAgent): string {
  const type = agent.type ?? agent.name;
  return [type ? subagentTypeLabel(type) : type, agent.description].filter(Boolean).join(' ');
}

const BACKEND_LABEL: Record<string, string> = {
  'claude-code': 'Claude',
  codex: 'Codex',
  commandcode: 'Command Code',
  opencode: 'OpenCode',
  gemini: 'Gemini',
  api: 'API',
  demo: '데모',
};

export function backendLabel(backend: string | undefined): string {
  if (!backend) return 'AI';
  return BACKEND_LABEL[backend] ?? backend;
}

/**
 * desk가 다루는 세션: 칸에 열 수 있는 것만(계획 승인 같은 세션 밖 항목은 뺀다). 같은 스페이스(프로젝트)끼리 모으고,
 * 스페이스 차례는 받은 목록에서 처음 나온 차례다(서버가 손댈 것을 먼저 준다). 스페이스 안에서는 받은 차례 그대로다
 */
export function deskSessions(items: readonly DeskItem[]): DeskItem[] {
  const sessions = items.filter((item) => !item.id.startsWith('plan:'));
  const order = new Map<string, number>();
  for (const item of sessions) if (!order.has(item.projectName)) order.set(item.projectName, order.size);
  return sessions
    .map((item, index) => ({ item, index }))
    .sort((a, b) => order.get(a.item.projectName)! - order.get(b.item.projectName)! || a.index - b.index)
    .map((entry) => entry.item);
}

export interface Space {
  name: string;
  /** 이 스페이스의 세션 순서(deskSessions 순서) */
  sessions: number[];
  /** 소속 세션 가운데 가장 급한 상태 */
  status: StatusBadge;
}

/** 급한 차례: 사람이 손댈 것 > 오류 > 작업 중 > 괜찮음 > 쉼 */
const URGENCY: Record<Tone, number> = { warn: 4, fail: 3, busy: 2, ok: 1, muted: 0 };

export function deskSpaces(items: readonly DeskItem[], unseen: ReadonlySet<string> = new Set()): Space[] {
  const spaces: Space[] = [];
  deskSessions(items).forEach((item, index) => {
    let space = spaces.at(-1);
    if (space?.name !== item.projectName) {
      space = { name: item.projectName, sessions: [], status: agentStatus(item, { unseen: unseen.has(item.id) }) };
      spaces.push(space);
    }
    space.sessions.push(index);
    const status = agentStatus(item, { unseen: unseen.has(item.id) });
    if (URGENCY[status.tone] > URGENCY[space.status.tone]) space.status = status;
  });
  return spaces;
}

/** 이만큼 소식이 없으면 지난 것으로 본다. 확인 필요에서 접는 실패(cards.ts의 staleFailure)와 사이드바·되살린 칸이 같이 쓴다 */
export const STALE_FAILURE_MS = 7 * 86_400_000;

/** 마지막 소식 시각: 지금 도구의 때와 마지막 활동 가운데 늦은 것. 읽을 수 없으면 undefined */
export function lastSignal(item: DeskItem): number | undefined {
  const times = [item.now?.at, item.lastActivityAt].map((iso) => (iso ? Date.parse(iso) : NaN)).filter(Number.isFinite);
  return times.length ? Math.max(...times) : undefined;
}

/**
 * 끝난 지 7일이 지난 세션인가(#1980). 도는 것(작업·준비·검증 중), 사람을 기다리는 것, 시각을 모르는 것은 아니다.
 * kept는 사람이 표시했거나(!) 아직 안 본 세션 id로, 이것도 지난 것으로 치지 않는다
 */
export function endedLongAgo(item: DeskItem, now: number, kept: ReadonlySet<string> = new Set()): boolean {
  if (kept.has(item.id) || item.state === 'working' || item.state === 'booting') return false;
  const { tone } = headStatus(item);
  if (tone === 'warn' || tone === 'busy') return false;
  const last = lastSignal(item);
  return last !== undefined && now - last > STALE_FAILURE_MS;
}

/** 터미널 CLI가 사람을 부른 까닭. terminal.waiting(#920), 옛 서버의 개입 사유 문자열 차례로 본다 */
export function attentionKind(item: DeskItem): 'permission' | 'question' | 'input' | 'approval' | 'idle' | undefined {
  if (item.terminal?.waiting) return item.terminal.waiting;
  if (item.attention === 'approval') return 'approval';
  return undefined;
}

/** 기다림의 글과 색: 권한은 노랑(급함의 색), 답은 보라, 입력 필요는 청록(#921) */
const ATTENTION: Record<'permission' | 'question' | 'input' | 'approval', { label: string; color?: ColorToken }> = {
  permission: { label: '권한 대기' },
  question: { label: '답 기다림', color: 'purple' },
  input: { label: '입력 필요', color: 'teal' },
  approval: { label: '승인 대기' },
};

/**
 * 에이전트가 지금 무엇을 하는가. 사람이 손대야 하는 것(권한·답·입력)을 먼저 본다.
 * unseen이면 끝났지만 아직 보지 않은 세션이다(#922): 쉬는 CLI를 "끝남"(초록)으로 보이고, 본 뒤에는 흐린 "CLI 대기"다
 */
export function agentStatus(item: DeskItem, options: { unseen?: boolean } = {}): StatusBadge {
  const kind = attentionKind(item);
  if (kind && kind !== 'idle') {
    const { label, color } = ATTENTION[kind];
    return { label, tone: 'warn', ...(color ? { color } : {}) };
  }
  // 사람이 끊은 턴으로 추정한 것(ADR-304): 작업 중이 아니다. 끝났다는 증거도 아니라 흐린 글로 "추정"임을 밝힌다. 다음 훅이 오면 사라진다
  if (item.state === 'working' && item.terminal?.inferred === 'interrupted') return { label: '끊긴 듯함(추정)', tone: 'muted' };
  // 사용 한도에 걸려 CLI가 이어 가기를 기다린다(ADR-385). 사람이 할 일이 없어 흐린 글이다
  if (item.state === 'working' && item.terminal?.limitWait) return { label: '한도 기다림', tone: 'muted' };
  if (item.state === 'working') return { label: '작업 중', tone: 'busy' };
  // 샌드박스와 서비스를 띄우는 중(#944). "켜는 중"은 무엇을 켜는지 몰랐다
  if (item.state === 'booting') return { label: '준비 중', tone: 'busy' };
  if (item.state === 'error') return { label: '오류', tone: 'fail' };
  if (item.state === 'stopped') return { label: '멈춤', tone: 'muted' };
  // 작업 카드 계획이 끝나 자원을 돌려준 레인(#868)
  if (item.state === 'done') return { label: '끝남', tone: 'ok' };
  // 샌드박스를 아직 켜지 않았어도(지연 기동) CLI가 떠 있으면 꺼진 것이 아니다(#956). 일을 시작했으면 작업 중이다
  if (item.state === 'dormant' && item.terminal?.cli !== 'up') return { label: '꺼짐', tone: 'muted' };
  if (item.state === 'dormant' && item.workingSince) return { label: '작업 중', tone: 'busy' };
  if (options.unseen) return { label: '끝남', tone: 'ok' };
  if (item.terminal?.cli === 'up') return { label: 'CLI 대기', tone: 'muted' };
  return { label: '쉼', tone: 'muted' };
}

/**
 * 끝난 요청에서 관문이 거절한 쓰기 수(#956). 작업 중이거나 검증을 통과했으면 0이다.
 * 쓰기가 모두 거절된 요청은 에이전트가 "끝냈습니다"라고 해도 바뀐 것이 없을 수 있다(완료 선언을 믿지 않는다)
 */
export function deniedWrites(item: DeskItem): number {
  const denied = item.turnDenied ?? 0;
  if (denied <= 0 || item.state === 'working' || item.state === 'booting' || item.gate?.state === 'passed') return 0;
  if (agentStatus(item).tone === 'busy') return 0;
  return denied;
}

/**
 * 카드 머리의 상태(#934). 사람이 손댈 것(권한·답·입력) > 오류 > 검증 실패·확인 필요 > 작업 중 > 검증 중 > 그 밖.
 * 검증 실패를 구석이 아니라 머리에 올려, 칸 머리도 같은 판정을 쓴다(#959). "CLI 대기"(흐림)와 "실패"(빨강)가 한 카드에 엇갈려 보이지 않게 한다
 */
export function headStatus(item: DeskItem, unseen = false): StatusBadge {
  const status = agentStatus(item, { unseen });
  if (status.tone === 'warn' || status.tone === 'fail') return status;
  if (item.gate?.state === 'failed' || item.attention === 'gate_failed') return { label: '검증 실패', tone: 'fail' };
  if (item.attention === 'needs_review') return { label: '확인 필요', tone: 'warn' };
  if (item.state === 'working' || status.tone === 'busy') return status;
  if (item.gate?.state === 'verifying') return { label: '검증 중', tone: 'busy' };
  // 쓰기가 거절된 채 끝난 요청은 성공처럼 보이지 않게 한다(#956). "끝냈습니다"라는 답만으로는 바뀐 것이 있는지 모른다
  const denied = deniedWrites(item);
  if (denied > 0) return { label: `쓰기 ${denied}번 거절`, tone: 'fail' };
  // 끝난 세션은 결과를 머리에 올린다(#944). 흐린 "CLI 대기"나 안 본 "끝남"만으로는 통과했는지 모른다(#956)
  if ((status.tone === 'muted' || status.tone === 'ok') && item.gate?.state === 'passed') return { label: item.gate.passedStages ? `검증 통과 ${item.gate.passedStages}단계` : '검증 통과', tone: 'ok' };
  return status;
}

/** 급한 정도(#922): 권한·질문·입력 4 > 오류·검증 실패·확인 필요·쓰기 거절 3 > 끝남(안 봄) 2 > 작업 중 1 > 쉼 0 */
export function urgencyRank(item: DeskItem, unseen: boolean): number {
  const status = agentStatus(item, { unseen });
  if (status.tone === 'warn') return 4;
  const gate = gateStatus(item);
  if (status.tone === 'fail' || gate?.tone === 'fail' || gate?.tone === 'warn' || deniedWrites(item) > 0) return 3;
  if (unseen && status.tone === 'ok') return 2;
  if (status.tone === 'busy') return 1;
  return 0;
}

/** 급한 순으로 놓는다. 같은 정도면 받은 차례다. 스페이스 차례는 deskSessions가 처음 나온 차례로 잡으니 가장 급한 세션이 든 스페이스가 위로 온다 */
export function byUrgency(items: readonly DeskItem[], unseen: ReadonlySet<string>): DeskItem[] {
  return items
    .map((item, index) => ({ item, index, rank: urgencyRank(item, unseen.has(item.id)) }))
    .sort((a, b) => b.rank - a.rank || a.index - b.index)
    .map((entry) => entry.item);
}

/** 앞 목록의 차례를 지킨다(고르는 동안 커서 밑 줄이 움직이지 않게, #922). 내용은 새 목록 것이고 새 항목은 끝에 받은 차례로 둔다 */
export function keepOrder(before: readonly DeskItem[], after: readonly DeskItem[]): DeskItem[] {
  const at = new Map(before.map((item, index) => [item.id, index]));
  return after
    .map((item, index) => ({ item, index, at: at.get(item.id) ?? before.length + index }))
    .sort((a, b) => a.at - b.at)
    .map((entry) => entry.item);
}

/** 게이트가 마지막으로 무엇을 판정했는가. 서버가 gate를 주지 않으면 개입 사유에서 실패·확인 필요만 읽는다 */
export function gateStatus(item: DeskItem): StatusBadge | undefined {
  if (item.attention === 'needs_review') return { label: '확인 필요', tone: 'warn' };
  if (item.gate) {
    if (item.gate.state === 'verifying') return { label: '검증 중', tone: 'busy' };
    if (item.gate.state === 'passed') return { label: '통과', tone: 'ok' };
    if (item.gate.state === 'failed') return { label: '실패', tone: 'fail' };
    return undefined;
  }
  if (item.attention === 'gate_failed') return { label: '실패', tone: 'fail' };
  return undefined;
}

/** 지난 시간을 짧게: 42초, 23분, 1시간4분, 2시간(#935) */
export function shortElapsed(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds}초`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}분`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours}시간${rest}분` : `${hours}시간`;
}

const TAG_WORD: Record<'permission' | 'question' | 'input' | 'approval', string> = { permission: '권한', question: '질문', input: '입력', approval: '승인' };

/**
 * 사이드바 세션 줄 오른쪽의 짧은 상태 글(#935). 점 색만으로는 뜻을 모른다.
 * 급한 순(urgencyRank와 같은 차례)으로 하나만 고른다: 기다림 > 오류 > 검증 실패·확인 필요 > 끝남(안 봄) > 작업 중이면 지난 시간 > 검증 중.
 * 그냥 쉬면 비운다. 작업 중이어도 요청을 시작한 시각(workingSince)을 모르면 비운다
 */
export function sessionTag(item: DeskItem, unseen: boolean, now: number): { text: string; tone: Tone; color?: ColorToken } | undefined {
  const status = agentStatus(item, { unseen });
  const kind = attentionKind(item);
  if (kind && kind !== 'idle') return { text: TAG_WORD[kind], tone: status.tone, ...(status.color ? { color: status.color } : {}) };
  if (status.tone === 'fail') return { text: '오류', tone: 'fail' };
  const gate = gateStatus(item);
  if (gate?.tone === 'fail') return { text: '실패', tone: 'fail' };
  if (gate?.tone === 'warn') return { text: '확인', tone: 'warn' };
  if (deniedWrites(item) > 0) return { text: '거절', tone: 'fail' };
  if (status.tone === 'ok') return { text: '끝남', tone: 'ok' };
  if (item.state === 'working') {
    const since = item.workingSince ? Date.parse(item.workingSince) : NaN;
    return Number.isFinite(since) ? { text: shortElapsed(now - since), tone: 'busy' } : undefined;
  }
  if (gate?.tone === 'busy') return { text: '검증', tone: 'busy' };
  return undefined;
}

/** 사이드바에서 세션 아래에 펴는 서브에이전트 줄 수의 상한(넘으면 "외 N개"). 세션 하나가 사이드바를 다 차지하지 않게 한다 */
export const SIDE_AGENT_MAX = 4;

/** 사람이 세션마다 펴거나 접은 것. 둘 다 없으면 작업 중인 서브에이전트가 있는 세션만 편다 */
export interface SideFold {
  open?: readonly string[];
  closed?: readonly string[];
  /** 지난 세션 묶음을 편 스페이스 이름(#1980) */
  past?: readonly string[];
}

/** 지난 세션 묶음을 가르는 데 쓰는 것 */
export interface PastView {
  /** 열린 칸의 세션 id. 접힌 묶음에 있어도 보인다 */
  pinned: ReadonlySet<string>;
  /** 표시했거나 아직 안 본 세션 id. 지난 것으로 치지 않는다 */
  kept: ReadonlySet<string>;
  now: number;
}

/** 스페이스 하나에서 보일 세션 줄(deskSessions 순서)과 지난 세션 줄 */
export interface SideSpace {
  shown: number[];
  /** 「지난 세션 N개」의 N. 접었으면 숨긴 수, 폈으면 지난 세션 수. 0이면 그 줄이 없다 */
  past: number;
  open: boolean;
}

/** 끝난 지 7일이 지난 세션을 접는다(#1980). 고른 세션과 칸에 열린 세션은 접힌 묶음에 있어도 보인다. 차례는 그대로다 */
export function sideSpace(sessions: readonly DeskItem[], space: Space, selected: number, fold: SideFold, view: PastView): SideSpace {
  const past = space.sessions.filter((index) => endedLongAgo(sessions[index]!, view.now, view.kept));
  const open = fold.past?.includes(space.name) === true;
  const hidden = new Set(open ? [] : past.filter((index) => index !== selected && !view.pinned.has(sessions[index]!.id)));
  return { shown: space.sessions.filter((index) => !hidden.has(index)), past: open ? past.length : hidden.size, open };
}

/** 사이드바 세션 아래에 보이는 서브에이전트: 줄로 그릴 것, 줄에 못 올린 수(more), 접어 둔 끝남 수(finished) */
export interface SideAgents {
  agents: DeskAgent[];
  more: number;
  finished: number;
}

/**
 * 세션 아래에 펼칠 서브에이전트. 접은 세션이나, 펴지 않았고 작업 중인 것이 없는 세션은 없다(undefined).
 * 자동으로 펴면 작업 중인 것만 줄로 보이고 끝난 것은 "끝남 N"으로 접힌다. →로 편 세션은 모두 줄로 보인다
 */
export function sideAgents(item: DeskItem, fold: SideFold = {}): SideAgents | undefined {
  const subs = (item.agents ?? []).filter((agent) => agent.kind === 'subagent');
  if (subs.length === 0 || fold.closed?.includes(item.id)) return undefined;
  const open = fold.open?.includes(item.id) === true;
  const working = subs.filter((agent) => agent.state === 'working');
  if (!open && working.length === 0) return undefined;
  const pool = open ? subs : working;
  const agents = pool.slice(0, SIDE_AGENT_MAX);
  const finished = open ? 0 : subs.filter((agent) => agent.state === 'done').length;
  // 자동으로 편 세션에서 줄에 올리지 않은 것: 상한을 넘은 작업 중 + 끝남도 작업 중도 아닌 것(대기)
  const more = pool.length - agents.length + (open ? 0 : subs.length - working.length - finished);
  return { agents, more, finished };
}

/** 사이드바에서 고를 수 있는 줄: 세션, 고른 세션이 든 스페이스의 세션 아래에 펴진 서브에이전트, 그 스페이스의 지난 세션 줄 */
export interface SideTarget {
  /** deskSessions 순서. 지난 세션 줄이면 지금 고른 세션 */
  index: number;
  /** 서브에이전트 줄이면 그 id */
  agent?: string;
  /** 지난 세션 줄이면 그 스페이스 이름 */
  past?: string;
}

export function sideTargets(items: readonly DeskItem[], selected: number, fold: SideFold = {}, view: PastView = { pinned: new Set(), kept: new Set(), now: Date.now() }): SideTarget[] {
  const sessions = deskSessions(items);
  return deskSpaces(items).flatMap((space) => {
    const current = space.sessions.includes(selected);
    const { shown, past } = sideSpace(sessions, space, selected, fold, view);
    // 지난 세션만 있는 다른 스페이스도 ↑↓로 갈 수 있게 첫 세션은 남긴다(고르면 보인다)
    const reachable = shown.length ? shown : space.sessions.slice(0, 1);
    return [
      ...reachable.flatMap((index): SideTarget[] => [
        { index },
        ...(current ? (sideAgents(sessions[index]!, fold)?.agents ?? []).map((agent) => ({ index, agent: agent.id })) : []),
      ]),
      ...(current && past > 0 ? [{ index: selected, past: space.name }] : []),
    ];
  });
}

/**
 * 사이드바 줄. 스페이스마다 한 줄(가장 급한 상태 점, 이름, 세션 수)이고, 고른 세션이 든 스페이스 아래에만 세션을 한 줄씩 편다.
 * slots는 세션 id → 열린 칸 번호(1부터), flagged는 알린 뒤 아직 보지 않은 세션(!로 보인다, #864), unseen은 끝났지만 아직 보지 않은 세션(#922)
 */
export function sidebarRows(
  items: readonly DeskItem[],
  selected: number,
  slots: ReadonlyMap<string, number>,
  width: number,
  flagged: ReadonlySet<string> = new Set(),
  theme: Theme = DEFAULT_THEME,
  unseen: ReadonlySet<string> = new Set(),
  now: number = Date.now(),
  /** past는 고른 줄이 지난 세션 줄일 때 그 스페이스 이름 */
  side: { fold?: SideFold; agent?: string; past?: string } = {},
): SidebarRow[] {
  const sessions = deskSessions(items);
  const tails = titleTails(sessions);
  const muted = fg(theme, 'muted');
  const folder: SidebarRow = { text: fitAnsi(`${fg(theme, 'accent')} + 폴더 열기${RESET}`, width), selected: false, action: 'folder' };
  if (sessions.length === 0) {
    return [
      { text: fit(' 세션이 없습니다', width), selected: false },
      { text: fit(' Ctrl-b n 새 요청', width), selected: false },
      { text: fit(' 또는 셸에서 claude', width), selected: false },
      { text: fit('', width), selected: false },
      folder,
    ];
  }
  const rows: SidebarRow[] = [{ text: fitAnsi(`${muted} 스페이스${RESET}`, width), selected: false }];
  const current = sessions[selected]?.projectName;
  for (const space of deskSpaces(items, unseen)) {
    const open = space.name === current;
    const count = `${muted}${space.sessions.length}${RESET}`;
    // 이름이 넘치면 말줄임표로 자른다(fitAnsi는 표시 없이 잘라 이름이 다른 이름처럼 보였다). 앞 " ○ "가 3칸, 뒤 세션 수와 빈칸 둘
    const room = width - 3 - String(space.sessions.length).length - 2;
    const name = room > 1 && stringWidth(space.name) > room ? fit(space.name, room).trimEnd() : space.name;
    const head = `${open ? fg(theme, 'text') : ''} ${statusMark(space.status, theme)} ${open ? '\x1b[1m' : ''}${name}${RESET}`;
    rows.push({ text: spreadPlain(head, count, String(space.sessions.length).length, width), selected: false, space: space.name });
    if (!open) continue;
    const view: PastView = { pinned: new Set(slots.keys()), kept: new Set([...flagged, ...unseen]), now };
    const listed = sideSpace(sessions, space, selected, side.fold ?? {}, view);
    for (const index of listed.shown) {
      const item = sessions[index]!;
      const slot = slots.get(item.id);
      const flag = flagged.has(item.id) ? `${fg(theme, 'yellow')}!${RESET}` : '';
      const tag = sessionTag(item, unseen.has(item.id), now);
      const word = tag ? `${fg(theme, statusColor({ label: tag.text, ...tag }))}${tag.text}${RESET}` : '';
      const parts = [word, flag, slot ? `${muted}${slot}${RESET}` : ''].filter(Boolean);
      const marks = parts.join(' ');
      const marksWidth = (tag ? stringWidth(tag.text) : 0) + (flag ? 1 : 0) + (slot ? String(slot).length : 0) + Math.max(0, parts.length - 1);
      // 좁으면 제목 끝에 …를 붙여 잘렸다는 것을 보인다(#944)
      const room = (marksWidth && marksWidth + 3 < width ? width - marksWidth - 2 : width) - 5;
      // 같은 제목끼리는 끝에 가르는 꼬리를 붙인다(자리가 모자라면 붙이지 않는다)
      const tail = tails.get(item.id);
      const title = tail && room >= stringWidth(tail) + 5 ? `${ellipsize(item.title, room - stringWidth(tail) - 1)} ${muted}${tail}${RESET}` : ellipsize(item.title, room);
      const line = `   ${statusMark(agentStatus(item, { unseen: unseen.has(item.id) }), theme)} ${title}`;
      const shown = sideAgents(item, side.fold);
      // 고른 서브에이전트 줄이 지금 보이면 그 줄이 고른 줄이다(세션 줄은 고른 줄이 아니다)
      const picked = index === selected && side.agent !== undefined && shown?.agents.some((agent) => agent.id === side.agent) ? side.agent : undefined;
      rows.push({ text: spreadPlain(line, marks, marksWidth, width), selected: index === selected && picked === undefined && side.past !== space.name, item: index });
      const facts = branchLine(item, width, theme);
      if (facts) rows.push({ text: facts, selected: false, item: index });
      if (!shown) continue;
      const summary = [shown.more > 0 ? `외 ${shown.more}개` : '', shown.finished > 0 ? `끝남 ${shown.finished}` : ''].filter(Boolean).join(' · ');
      shown.agents.forEach((agent, at) => {
        const last = !summary && at === shown.agents.length - 1;
        rows.push({ text: agentLine(agent, { width, theme, now, lead: '  ', indent: 1, last, compact: true }), selected: agent.id === picked, item: index, agent: agent.id });
      });
      if (summary) rows.push({ text: fitAnsi(`   ${fg(theme, 'border')}└ ${RESET}${muted}${summary}${RESET}`, width), selected: false, item: index });
    }
    if (listed.past > 0) rows.push({ text: fitAnsi(`   ${muted}${listed.open ? '▾' : '▸'} 지난 세션 ${listed.past}개${RESET}`, width), selected: side.past === space.name, past: space.name });
  }
  rows.push(folder);
  return rows;
}

/**
 * 세션 줄 아래의 브랜치·바뀐 파일 줄(#1675). 모르는 것은 적지 않고, 둘 다 모르면 줄이 없다.
 * 좁으면 개수(짧고 바뀌는 값)를 온전히 남기고 브랜치를 …로 줄인다
 */
function branchLine(item: DeskItem, width: number, theme: Theme): string | undefined {
  const branch = cleanText(item.branch).replace(/\s+/g, ' ').trim();
  const count = typeof item.pendingFiles === 'number' && Number.isSafeInteger(item.pendingFiles) && item.pendingFiles >= 0 ? item.pendingFiles : undefined;
  if (!branch && count === undefined) return undefined;
  const muted = fg(theme, 'muted');
  const lead = '     ';
  const countText = count === undefined ? '' : count === 0 ? '변경 없음' : `파일 ${count}`;
  const countColor = count ? fg(theme, 'text') : muted;
  const glue = branch && countText ? ' · ' : '';
  const room = width - stringWidth(lead) - stringWidth(glue) - stringWidth(countText);
  // 브랜치가 들어갈 자리가 두 칸도 없으면 개수만 남긴다
  const shown = branch && room >= 2 ? ellipsize(`⎇ ${branch}`, room) : '';
  const parts = [shown ? `${muted}${shown}${RESET}` : '', shown && countText ? `${muted} · ${RESET}` : '', countText ? `${countColor}${countText}${RESET}` : ''].join('');
  return parts ? fitAnsi(`${lead}${parts}`, width) : undefined;
}

/**
 * 같은 프로젝트에서 제목이 똑같은 세션을 가르는 꼬리(세션 id → 꼬리). 묶음 안의 마지막 활동 날짜("M/D", 이 컴퓨터 시각)가 모두 다르면
 * 날짜를, 하나라도 겹치거나 모르면 묶음 모두에 id 앞 네 자리("#b917")를 붙인다. 제목이 하나뿐인 세션은 꼬리가 없다
 */
export function titleTails(items: readonly DeskItem[]): Map<string, string> {
  const groups = new Map<string, DeskItem[]>();
  for (const item of items) {
    const key = `${item.projectName}\u0000${item.title}`;
    groups.set(key, [...(groups.get(key) ?? []), item]);
  }
  const tails = new Map<string, string>();
  for (const group of groups.values()) {
    if (group.length < 2) continue;
    const days = group.map((item) => {
      const at = new Date(item.lastActivityAt);
      return Number.isFinite(at.getTime()) ? `${at.getMonth() + 1}/${at.getDate()}` : undefined;
    });
    const byDay = days.every((day) => day !== undefined) && new Set(days).size === days.length;
    group.forEach((item, at) => tails.set(item.id, byDay ? days[at]! : `#${item.id.slice(0, 4)}`));
  }
  return tails;
}

/** 넘치면 …로 줄인다 */
function ellipsize(text: string, width: number): string {
  if (width <= 0 || stringWidth(text) <= width) return text;
  // fit이 넘친 글을 width-1칸에서 자르고 …를 붙인다
  return fit(text, width).trimEnd();
}

/** 왼쪽 글과 오른쪽 표시(폭 rightWidth)를 width칸 한 줄에 놓는다. 오른쪽 끝에 한 칸 띄운다 */
function spreadPlain(left: string, right: string, rightWidth: number, width: number): string {
  if (!rightWidth) return fitAnsi(left, width);
  if (rightWidth + 3 >= width) return fitAnsi(left, width);
  return `${fitAnsi(left, width - rightWidth - 2)} ${right} `;
}
