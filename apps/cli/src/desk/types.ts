/**
 * `jangseung desk`가 스튜디오 API에서 받는 값의 꼴. 스튜디오 코드(apps/studio)를 가져오지 않고 필요한 필드만 적는다 —
 * desk는 스튜디오의 얇은 손님이고, 옛 서버가 주지 않는 필드(terminal·gate·costUsd)는 없을 수 있다
 */

/** 병합 미리 재생 요약(서버 `MergePreviewSummary`와 같은 모양) */
export interface DeskMergePreview {
  conflicts: Array<{ peer: string; peerLabel?: string; files: string[]; total: number }>;
  unknown: Array<{ peer: string; peerLabel?: string; reason: string }>;
  clean: number;
}

/** `/api/agents` 항목(AgentItem)에서 desk가 쓰는 것 */
export interface DeskItem {
  kind: 'session' | 'lane' | 'fleet';
  /** 레인·플릿 구성원의 세션이 지워져 기록만 남았다. 열거나 고칠 수 없어 desk에 올리지 않는다 */
  sessionMissing?: boolean;
  /** 세션 id. 계획 승인 대기는 `plan:<id>`라 세션이 아니다 */
  id: string;
  title: string;
  projectName: string;
  state: 'working' | 'idle' | 'booting' | 'dormant' | 'stopped' | 'done' | 'error';
  /** 개입이 필요한 까닭(question·approval·needs_review·gate_failed). 터미널 CLI가 기다리는 것은 terminal.waiting에 있다 */
  attention?: string;
  /** 개입이 필요한 까닭 한 줄(검증 실패 요약, 확인 필요의 첫 어긋남). 모르면 없다 */
  reason?: string;
  backend?: string;
  lastActivityAt: string;
  /** 지금 요청(턴)을 시작한 시각. 작업 중일 때만 있다(#933). 옛 서버는 주지 않는다 */
  workingSince?: string;
  /** 샌드박스를 띄우기 시작한 시각. 띄우는 중일 때만 있다(#961). 옛 서버는 주지 않는다 */
  bootingSince?: string;
  /** 이번(끝났으면 마지막) 요청에서 관문이 거절한 쓰기 수(#955). 거절이 없었으면 없다. 옛 서버는 주지 않는다 */
  turnDenied?: number;
  /** 같은 프로젝트의 다른 세션과 최신 체크포인트를 합치면 충돌하거나 확인하지 못한 상대가 있다. 알림만 한다(게이트·상태에 영향 없음). 옛 서버는 주지 않는다 */
  mergePreview?: DeskMergePreview;
  /**
   * 터미널 세션일 때: CLI가 떠 있는가, 무엇을 기다리는가(권한·질문·입력 필요·쉬며 기다림), 그 까닭 한 줄(#920).
   * 옛 서버는 권한만 준다
   */
  terminal?: { cli: 'up' | 'down'; waiting?: 'permission' | 'question' | 'input' | 'idle'; message?: string; draft?: string; inferred?: 'interrupted'; limitWait?: { since: string; until: string } };
  /** 권한을 묻기 시작한 시각(ADR-386). 권한을 기다릴 때만 있다. 묻는 내용은 활동 기록 통로로 따로 받는다. 옛 서버는 주지 않는다 */
  permissionAt?: string;
  /** 게이트: 지금 검증 중인가, 마지막 판정, 체크포인트 수 */
  gate?: { state: 'verifying' | 'passed' | 'failed' | 'none'; checkpoints: number; passedStages?: number };
  /** 세션 누적 비용(달러) */
  costUsd?: number;
  /** 세션 토큰 합 */
  tokens?: DeskUsage;
  /** 터미널 CLI의 메인·서브에이전트별 내역(#843). 옛 서버는 주지 않는다 */
  agents?: DeskAgent[];
  /** 이 에이전트가 할 수 있는 범위(#843) */
  capabilities?: DeskCapabilities;
  /** 세션을 띄운 AI 계정(#885). 기본 계정이면 없다 — 그 CLI의 기본 계정(id가 CLI 이름)이다 */
  accountId?: string;
  /** 다음 요청에 확인 선언 변경 허용이 켜져 있다(#916, ADR-164) */
  checkChangesArmed?: true;
  /** 메인 에이전트가 지금 쓰는 도구와 대상(#920). 옛 서버는 주지 않는다 */
  now?: DeskNow;
  /** 에이전트의 할 일 목록 진행(#920) */
  todos?: DeskTodos;
  /** 문맥 창이 찬 정도(#920) */
  context?: DeskContext;
  /** 상태 줄이 알린 한도·캐시 적중률·비용·effort(#1468). 알린 것만 있다. 옛 서버는 주지 않는다 */
  usage?: DeskSessionUsage;
  /** 터미널 CLI가 알린 지금의 모델 이름(#1439). 알리지 않았거나 옛 서버면 없다(모름) */
  model?: string;
  /** 같은 세션에서 모델이 바뀐 것을 보았다(#1439). 옛 서버는 주지 않는다 */
  modelChange?: { from: string; to: string };
  /** 마지막 답의 앞부분(200자 안, #920) */
  lastMessage?: string;
  /**
   * 세션·사람 토큰 한도에 대한 사용 비율(#1427). percent가 없으면 사용량을 읽지 못한 것(모름)이다. 한도가 없거나 옛 서버면 없다
   */
  tokenLimit?: { kind: 'session' | 'user'; limit: number; used?: number; percent?: number };
  /**
   * 같은 게이트 실패가 연속으로 되풀이되어 사람에게 알린 상태(#1568). checks는 실패한 검사 이름(서버가 거른 글). 없으면 되풀이가 아니거나 옛 서버다
   */
  gateRepeat?: { count: number; checks: string };
  /**
   * 가장 최근 체크포인트가 알릴 만큼 컸다는 표시(ADR-269): 바뀐 파일 수·줄 수(추가+삭제, 잠금 파일 제외)와 가장 많이 바뀐 파일(서버가 거른 글). 없으면 크지 않거나 셀 수 없었거나 옛 서버다
   */
  changeSize?: { sha?: string; files: number; lines: number; top?: string };
  /** 세션이 일하는 Git 브랜치. 모르거나 옛 서버면 없다(추정하지 않는다) */
  branch?: string;
  /** 마지막 체크포인트 이후 바뀐 파일 수(변경 화면과 같은 기준, 몇 초 전 값일 수 있다). 0은 바뀐 것이 없음이고, 모르거나 옛 서버면 없다 */
  pendingFiles?: number;
}

export interface DeskNow {
  /** CLI의 도구 이름(Edit, Bash, mcp__...) */
  tool: string;
  /** Bash는 명령 첫 줄, 파일 도구는 경로, Grep은 패턴, Agent는 설명 */
  target?: string;
  at: string;
  /** 도구가 아직 끝나지 않았다(#933). 도구 끝 훅을 보내는 CLI에서만 온다. 없으면 모른다 */
  running?: boolean;
  /** 도구가 실패했거나 관문이 거절한 까닭 한 줄("거절됨: …", "중단됨", #942) */
  error?: string;
}

export interface DeskTodos {
  done: number;
  total: number;
  /** 지금 하는 항목 */
  current?: string;
}

export interface DeskContext {
  usedPct: number;
  used?: number;
  size?: number;
}

/** 세션 CLI의 상태 줄이 알린 사용량(스튜디오 terminal-activity.ts의 ActivityUsage와 같은 꼴). 보이는 데만 쓴다 */
export interface DeskSessionUsage {
  /** 5시간 한도: usedPct는 0~100, resetsAt은 ISO */
  fiveHour?: { usedPct: number; resetsAt: string };
  sevenDay?: { usedPct: number; resetsAt: string };
  /** 캐시 읽기 비율(0~1) */
  cacheHitRatio?: number;
  costUsd?: number;
  durationMs?: number;
  effort?: string;
}

export interface DeskUsage {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
}

/** 에이전트 내역 한 행(스튜디오 terminal-agents.ts의 TerminalAgentRow와 같은 꼴) */
export interface DeskAgent {
  id: string;
  name: string;
  kind: 'main' | 'subagent';
  state: 'working' | 'done' | 'idle';
  activity?: string;
  /** 서브에이전트 종류(Explore 등, #920). 인스턴스마다 한 행이다 */
  type?: string;
  /** 서브에이전트에게 맡긴 일 */
  description?: string;
  /** 지금 쓰는 도구와 대상 한 줄 */
  tool?: string;
  /** 서브에이전트가 시작한 시각(#933) */
  startedAt?: string;
  /** 서브에이전트의 마지막 소식 시각(#933) */
  lastAt?: string;
  /** 서브에이전트가 끝나며 남긴 마지막 답 한 줄(#942) */
  result?: string;
  tokens: DeskUsage;
  /** 이 행의 토큰을 모른다(#942). 그때 tokens는 0이니 "토큰 0"으로 보이지 않는다 */
  tokensUnknown?: boolean;
  costUsd?: number;
}

export interface DeskCapabilities {
  backend: string;
  model?: string;
  tools: string[] | 'cli-default';
  writeScope: string;
  permission: string;
}

export interface DeskOverview {
  items: DeskItem[];
}

export interface DeskProject {
  id: string;
  name: string;
  error?: string;
  /** 등록한 내 폴더(#916). 저장소 예제 프로젝트에는 없다 */
  folder?: string;
  /** 등록한 자리에 폴더가 없다(error와 함께) */
  missing?: boolean;
}

/** 세션 터미널 통로의 메시지(session-terminal.ts의 TerminalMessage와 같은 꼴) */
export type DeskTerminalMessage =
  | { kind: 'data'; data: string }
  | { kind: 'status'; state: 'closed' | 'opening' | 'open'; message?: string; size?: { cols: number; rows: number } }
  | { kind: 'exit'; code: number | null }
  | { kind: 'cli'; alive: boolean }
  | { kind: 'warning'; message: string };

/** 새 요청을 터미널로 보낸 결과(#836) */
/** AI 계정 하나(#885, GET /api/ai-accounts). builtin이면 파일에 없는 처음 기본 계정이다 */
export interface DeskAccount {
  id: string;
  name: string;
  backend: string;
  configDir?: string;
  sprite?: string;
  builtin?: boolean;
}

/** 계정 하나의 로그인 상태(#890, GET /api/ai-accounts/{id}/status). 각 CLI의 상태 확인 명령으로 잰다 */
export interface DeskAccountStatus {
  connected: boolean;
  installed: boolean;
  /** 아는 계정 종류(예: "Max 구독") */
  accountKind?: string;
  /** 연결되지 않았을 때 사람이 할 일 */
  reason?: string;
}

/** 로그인 진행(스튜디오 cli-accounts.ts의 LoginProgress에서 desk가 쓰는 것) */
export interface DeskLoginProgress {
  state: 'running' | 'exited' | 'cancelled' | 'timeout';
  lines: string[];
  url?: string;
  code?: string;
  exitCode?: number | null;
  error?: string;
  /** 끝난 뒤 다시 잰 상태 */
  status?: DeskAccountStatus;
}

/** 로그인 시작의 답. spawnable이 아니면(대화형 CLI) 사람이 칠 명령만 온다 */
export interface DeskLoginStart {
  spawnable: boolean;
  progress?: DeskLoginProgress;
  command?: string;
  note?: string;
}

/** 라우팅 규칙(스튜디오 lib/backend-rules.ts와 같은 꼴, #822·#885) */
export interface DeskRuleWhen {
  intent?: 'build' | 'ask';
  complexity?: Array<'simple' | 'normal' | 'complex'>;
  risk?: 'high' | 'normal';
  keywords?: string[];
}

export interface DeskRuleTarget {
  backend: string;
  model?: string;
  accountId?: string;
}

export interface DeskRule extends DeskRuleTarget {
  when: DeskRuleWhen;
}

export interface DeskRules {
  rules: DeskRule[];
  fallback?: DeskRuleTarget;
}

/** GET /api/routing/rules. 옛 스튜디오는 rules를 주지 않을 수 있다 */
export interface DeskRulesView {
  rules?: DeskRules;
  /** 저장한 규칙을 쓰지 못한 까닭 */
  error?: string;
  allowed: string[];
  defaultBackend: string;
}

export interface DeskStartResult {
  session: { id: string };
  routing?: { backend?: string; model?: string; matched?: string };
  terminal?: { opened: boolean; pasted: boolean; pasteError?: string };
  /** 세션은 만들었지만 터미널을 열지 못했거나(CLI 없음 등) 설계 승인 검사에 막혔다 */
  sendError?: string;
}

/** 미리보기(`/api/routing/preview`) */
export interface DeskPreview {
  backend: string;
  model?: string;
  rule: number | 'fallback' | 'default' | 'direct';
  matched: string;
  records?: Array<{ backend: string; passed: number; judged: number }>;
}

/** 사용량 한도 창 하나(5시간·주간). 카드의 막대로 보인다(#887). 채우는 쪽은 사용량 수집(#886·#889)이다 */
export interface DeskLimitWindow {
  /** 쓴 비율(0~100) */
  usedPercent: number;
  /** 다시 차는 때(ISO 8601) */
  resetsAt?: string;
}

export interface DeskLimits {
  fiveHour?: DeskLimitWindow;
  weekly?: DeskLimitWindow;
  /** 같은 계정으로 지금 동시에 도는 세션 수. 5시간 창이 문턱을 넘었고 둘 이상일 때만 있다(알림만, #1579) */
  concurrent?: number;
  /** concurrent가 있을 때 알리는 창(가장 찬 창). 없으면 5시간 */
  concurrentWindow?: 'five_hour' | 'weekly';
}

/** 계정의 한도 상태: ok 여유, warn 주의, exhausted 다 씀, idle 쉬는 중, unknown 모름(읽지 못함·꺼 둠), unsupported 해당 없음 */
export type DeskLimitStatus = 'ok' | 'warn' | 'exhausted' | 'idle' | 'unknown' | 'unsupported';

/** 계정 하나의 사용량 한도(GET /api/usage/limits, #886·#889). 스튜디오 usage-limits.ts의 AccountLimits에 이름·그림을 붙인 꼴 */
export interface DeskAccountLimits {
  id: string;
  backend: string;
  /** 계정 이름(기본 계정은 "기본"). 옛 서버는 주지 않는다 */
  name?: string;
  /** 그림 폴더 안의 그림 파일 이름 */
  sprite?: string;
  builtin?: boolean;
  plan?: string;
  status: DeskLimitStatus;
  windows: Array<{ kind: 'five_hour' | 'weekly' | 'other'; usedPercent: number; resetsAt?: string; minutes?: number }>;
  source: string;
  /** 마지막으로 읽은 시각(ISO) */
  fetchedAt?: string;
  /** 이번에 읽지 못해 지난 값을 보여 주는 중 */
  stale?: boolean;
  /** 읽지 못한 까닭 */
  error?: string;
  recommended?: boolean;
  /** 최근 소모 속도로 본 5시간 창 바닥 예상(#1864). 모델 자동 고르기와 같은 계산이다. Claude 계정만, 옛 서버는 주지 않는다 */
  fiveHourBurn?: DeskFiveHourBurn;
}

/**
 * 5시간 창 바닥 예상: unknown 모름 · not_exhausting 바닥나지 않음 · after_reset 초기화 뒤에 바닥 · near_reset 초기화 전 10분 안쪽에 바닥 ·
 * before_reset 초기화보다 10분 넘게 일찍 바닥(모델 자동 고르기가 한 단계 내린다)
 */
export interface DeskFiveHourBurn {
  state: 'unknown' | 'not_exhausting' | 'after_reset' | 'near_reset' | 'before_reset';
  unknownReason?: string;
  /** 시간당 사용률(%) */
  ratePerHour?: number;
  /** 이 속도면 바닥나는 시각(ISO) */
  exhaustsAt?: string;
  resetsAt?: string;
}

/** 한 기간 동안 CLI·모델 하나가 쓴 양(GET /api/usage/spend, #925) */
export interface DeskSpendRow {
  backend: string;
  model: string;
  tokens: number;
  calls: number;
  /** 모르면(단가 없음) 없다 */
  costUsd?: number;
  /** 비용이 단가 표로 낸 추정이다 */
  estimated: boolean;
}

export interface DeskSpendTotals {
  tokens: number;
  costUsd?: number;
  /** 합에 추정이 섞였다 */
  estimated: boolean;
  /** 단가가 없어 비용을 모르는 줄이 있다 */
  missingPrice: boolean;
  /** 토큰이 많은 줄부터 */
  rows: DeskSpendRow[];
}

/** 오늘과 최근 7일(오늘 포함) 쓴 양. 스튜디오 spend-state.ts의 SpendSummary와 같은 꼴 */
export interface DeskSpend {
  today: DeskSpendTotals;
  week: DeskSpendTotals;
  priceError?: string;
}

// ─── 실행·미리보기·저장소 화면(#895, Ctrl-b v) ───

export type DeskServiceState = 'starting' | 'probing' | 'ready' | 'failed' | 'stopped' | 'off';

/** 세션 스냅샷의 서비스 한 줄(스튜디오 ServiceView에서 쓰는 것) */
export interface DeskService {
  name: string;
  template: string;
  preview: 'browser' | 'openapi' | 'logs';
  state: DeskServiceState;
  url?: string;
  /** 원격 미리보기 게이트웨이 주소. 있으면 열 때마다 스튜디오에서 1회용 주소를 받는다 */
  previewUrl?: string;
  detail?: string;
}

/** 컨테이너 하나의 자원 사용량(스튜디오 ServiceUsage에서 쓰는 것) */
export interface DeskServiceUsage {
  service: string;
  containerName?: string;
  state: string;
  health?: string;
  cpuPercent?: number;
  memoryBytes?: number;
  memoryLimitBytes?: number;
  cpuLimit?: number;
  restartCount?: number;
  startedAt?: string;
}

export interface DeskCheckpoint {
  sha: string;
  shortSha: string;
  message: string;
  createdAt: string;
}

/** `/api/sessions/:id/events`의 스냅샷에서 이 화면이 쓰는 것 */
export interface DeskSessionView {
  id: string;
  projectId: string;
  status: string;
  error?: string;
  services: DeskService[];
  usage?: { at: string; services: DeskServiceUsage[] };
  checkpoints: DeskCheckpoint[];
  experimental?: boolean;
  /** 샌드박스에 닿지 않거나 컨테이너가 사라졌다. 있으면 서비스 상태를 믿을 수 없다 */
  sandboxLink?: DeskSandboxLink;
}

export interface DeskSandboxLink {
  state: 'unreachable' | 'missing';
  since: string;
  reason: string;
}

/** 세션 이벤트 가운데 이 화면이 접는 것. 나머지는 버린다 */
export type DeskSessionEvent =
  | { type: 'snapshot'; snapshot: DeskSessionView }
  | { type: 'status'; status: string; error?: string }
  | { type: 'service'; service: string; state: DeskServiceState; url?: string; previewUrl?: string; detail?: string }
  | { type: 'log'; service: string; text: string; at: string }
  | { type: 'usage'; at: string; services: DeskServiceUsage[] }
  | { type: 'sandbox_link'; link?: DeskSandboxLink }
  | { type: 'checkpoint'; checkpoint: DeskCheckpoint }
  | { type: string };

export interface DeskChecklistItem {
  id: string;
  title: string;
  status: 'pass' | 'warn' | 'fail' | 'skip';
  reason: string;
}

/** `GET /api/sessions/:id/submission`: 올리기 전 점검 */
export interface DeskSubmission {
  items: DeskChecklistItem[];
  score: { passed: number; total: number };
}

export type DeskRepoReason = 'no_remote' | 'unsupported_host' | 'no_token' | 'rate_limited' | 'error';

export interface DeskIssue {
  number: number;
  title: string;
  author: string;
  labels: string[];
  updatedAt: string;
  url: string;
  state: 'open' | 'closed';
}

export interface DeskPull extends DeskIssue {
  draft: boolean;
  headBranch: string;
  checkStatus?: 'success' | 'failure' | 'pending' | 'unknown';
}

/** `GET /api/projects/:id/repository/{issues,pulls}` */
export interface DeskRepoList {
  ok: boolean;
  remote?: { kind: string; display: string; webUrl?: string };
  reason?: DeskRepoReason;
  detail?: string;
  issues?: DeskIssue[];
  pulls?: DeskPull[];
}

/** 여러 AI 비교의 참가자 상태(스튜디오 fleet-types.ts의 FleetMemberStatus) */
export type DeskFleetMemberStatus = 'booting' | 'running' | 'done' | 'failed' | 'error' | 'cancelled' | 'awaiting_input';

/** 여러 AI 비교의 참가자 하나(#892, 스튜디오 FleetMemberView에서 desk가 쓰는 것). 세션을 만들지 못한 참가자는 sessionId가 `failed-`로 시작한다 */
export interface DeskFleetMember {
  sessionId: string;
  backend: string;
  modelId?: string;
  /** 고른 AI 계정(설정 폴더를 둔 계정). 없으면 그 CLI의 기본 계정 */
  accountId?: string;
  label: string;
  provider: string;
  status: DeskFleetMemberStatus;
  summary?: string;
  turns?: number;
  usage?: DeskUsage;
  costUsd?: number;
  checkpoint?: { sha: string; shortSha: string; files: string[] };
  startedAt?: string;
  finishedAt?: string;
}

/** 여러 AI 비교 하나(#892, GET /api/fleets·/api/fleets/{id}) */
export interface DeskFleet {
  id: string;
  projectId: string;
  projectName: string;
  request: string;
  createdAt: string;
  winnerSessionId?: string;
  members: DeskFleetMember[];
}

/** 새 비교의 참가자 하나(POST /api/fleets의 candidates). 같은 후보를 두 번 넣으면 독립 시도 둘이다 */
export interface DeskFleetCandidate {
  backend: string;
  model?: string;
  accountId?: string;
}

// ─── 요구사항·문서 화면(#894). 스튜디오 sessions.ts의 RequirementsSnapshot·TestsSnapshot·DocsTree와 agent의 ProjectStatusView에서 desk가 쓰는 필드만 ───

export type DeskRequirementStatus = '미착수' | '작업 중' | '검증됨' | '재확인 필요' | '실패';

/** 요구사항 하나(GET /api/sessions/:id/requirements의 requirements[]) */
export interface DeskRequirement {
  id: string;
  title: string;
  kind: string;
  priority: 'must' | 'should' | 'could' | string;
  acceptance: string[];
  rev?: number;
  status: DeskRequirementStatus;
  /** "이 요구사항 작업"이 CLI에 넣는 글(스튜디오가 만든다) */
  workPrefill: string;
  issue?: number;
  verifiedBy?: 'test' | 'docs' | 'manual' | 'none';
  lint?: Array<{ code: string; message: string; mustFix: boolean }>;
  ready?: boolean;
  scenarios?: Array<{ id: string; given: string; when: string; then: string }>;
  manualVerification?: { by: string; at: string; sha: string; note: string };
  evidence?: {
    tests?: Array<{ file: string; name: string }>;
    checkpoints?: Array<{ shortSha: string }>;
    missingScenarios?: string[];
  };
}

/** 추출 결과(웹의 "추출 결과" 하위 화면). 저장(apply)하면 docs/requirements.md가 된다 */
export interface DeskRequirementsDraft {
  requirements: Array<Omit<DeskRequirement, 'status' | 'workPrefill'>>;
  questions?: string[];
  assumptions?: string[];
  manualSteps?: string[];
  source?: string;
  savedAt?: string;
  appliedAt?: string;
}

export interface DeskRequirements {
  exists: boolean;
  requirements: DeskRequirement[];
  ready?: boolean;
  coverage?: { text: string; mustGapText?: string; needsRecheckText?: string };
  /** "전체 계획 세우기"가 CLI에 넣는 글. must 요구사항이 없으면 없다 */
  allMustHavesPrefill?: string;
  assumptions: string[];
  manualSteps: string[];
  draft?: DeskRequirementsDraft;
}

export interface DeskTestRow {
  file: string;
  name: string;
  displayName: string;
  line: number;
  requirementIds: string[];
  status: 'pass' | 'fail' | 'skip' | 'not-run';
  durationMs?: number;
  failureMessage?: string;
  /** 실패한 테스트에서만 있다. "이 테스트 고쳐 줘"가 CLI에 넣는 글 */
  fixPrefill?: string;
}

export interface DeskTests {
  services: Array<{
    service: string;
    running: boolean;
    supported: boolean;
    runner?: string;
    counts: { pass: number; fail: number; skip: number; notRun: number };
    lastRunAt?: string;
    error?: string;
    notice?: string;
    rows: DeskTestRow[];
  }>;
  requirementsWithoutTests: Array<{ id: string; title: string; prefill: string }>;
}

export interface DeskDocEntry {
  path: string;
  title: string;
}

export interface DeskProjectStatus {
  currentWork: { summary: string; items: readonly string[] };
  purpose: { items: ReadonlyArray<{ id: string; title: string; issue?: number }> };
  eta: { hasEstimate: boolean; summary: string };
  deliverables: { checkpoints: ReadonlyArray<{ shortSha: string; message: string; createdAt: string }>; pullRequestUrl?: string };
  risks: { items: readonly string[] };
  verification: { summary: string; byStatus: Readonly<Record<string, number>> };
  estimateVsActual: ReadonlyArray<{ id: string; label: string; estimateMinutes?: number; actualMinutes?: number; deltaMinutes?: number; note?: string }>;
  links: { roadmap: string; changelog: string; docsIndex: string };
}

// ─── 탐색형 QA(#916, `/api/sessions/:id/explore-qa`). 스튜디오의 ExploreQaRun에서 desk가 쓰는 것 ───

export interface DeskQaFinding {
  severity: 'blocker' | 'major' | 'minor';
  summary: string;
  where?: string;
  evidence?: string;
  observedAtAction?: number;
}

export interface DeskQaAction {
  index: number;
  tool: string;
  ok: boolean;
  detail?: string;
  newDiagnosticsCount: number;
  /** 그 동작 직후 찍은 화면의 산출물 식별자(`<runId>/<파일명>`) */
  artifact?: string;
  url: string;
  at?: number;
}

export interface DeskQaRejection {
  actionIndex?: number;
  tool?: string;
  reason: string;
  requests: Array<{ status: number; url: string }>;
}

export interface DeskQaRun {
  id: string;
  service: string;
  goal: { goal: string; startPath: string; confirmText?: string };
  status: 'running' | 'done';
  actions: DeskQaAction[];
  findings: DeskQaFinding[];
  expectedRejections?: DeskQaRejection[];
  texts: string[];
  result?: {
    status: 'pass' | 'fail' | 'inconclusive';
    reason: string;
    stoppedBy: string;
    unmetRejections?: DeskQaRejection[];
    diagnostics: { consoleErrors: string[]; pageErrors: string[]; failedRequests: string[]; blockedRequests: string[]; horizontalOverflowPx: number; accessibilityViolations: string[] };
  };
  error?: string;
  startedAt: number;
  finishedAt?: number;
}

export interface DeskQaStart {
  service: string;
  goal: string;
  startPath: string;
  confirmText?: string;
}

/**
 * 에이전트별 활동 기록(#1411, 스튜디오의 `GET /api/sessions/:id/agents/activity`). 스튜디오의 모듈을 가져오지 않고 같은 모양을 따로 둔다.
 * 글은 모두 서버가 준 것이라 화면에 그리기 전에 제어 글자와 ANSI를 지운다(inside.ts의 cleanText)
 */
export type ActivityKindView = 'read' | 'search' | 'edit' | 'write' | 'run' | 'other';
export type ActivityStateView = 'running' | 'done' | 'failed' | 'denied' | 'unknown';
/** 코드 조각을 남기지 않은 까닭: secret 비밀 파일, unknown 판정 못 함, large 원문이 상한을 넘음 */
export type ActivityWithheldView = 'secret' | 'unknown' | 'large';

export interface ActivityChangeView {
  file?: string;
  removed?: string;
  added?: string;
  patch?: string;
  truncated?: true;
}

export interface ActivityEntryView {
  id?: string;
  at: string;
  endedAt?: string;
  tool: string;
  kind: ActivityKindView;
  state: ActivityStateView;
  target?: string;
  changes?: ActivityChangeView[];
  command?: string;
  output?: string;
  error?: string;
  withheld?: ActivityWithheldView;
  truncated?: true;
}

export interface AgentActivityLogView {
  /** 메인은 'main', 서브에이전트는 인스턴스 id */
  id: string;
  main?: true;
  type?: string;
  description?: string;
  state?: 'working' | 'done';
  entries: ActivityEntryView[];
}

export interface ActivityLogView {
  agents: AgentActivityLogView[];
  /** 지금 권한을 묻는 도구의 내용(ADR-386). 묻지 않거나 옛 서버면 없다 */
  permission?: PermissionPeekView;
}

/** 권한을 묻는 도구가 하려는 일: 셸이면 명령, 고치기면 `- `·`+ `를 붙인 바뀌는 줄 */
export interface PermissionPeekView {
  /** 권한 표시의 시각. 목록의 permissionAt과 같을 때만 쓴다 */
  at: string;
  lines: string[];
  truncated?: true;
  /** 보이지 않는 글자를 지웠다 */
  stripped?: true;
  /** 내용을 싣지 않은 까닭 */
  withheld?: ActivityWithheldView;
}

/** 휴대폰 연결의 상태(스튜디오 GET /api/phone). 짝 맺은 기기와 귀가 열린 주소 */
export interface DeskPhoneView {
  /** 이 서버가 짝짓기를 허용하는가 */
  allowed: boolean;
  enabled: boolean;
  addresses: string[];
  pairing?: { expiresAt: number };
  devices: DeskPhoneDevice[];
  /** 이 컴퓨터 이름 */
  host?: string;
}

export interface DeskPhoneDevice {
  id: string;
  name: string;
  createdAt: number;
  lastSeenAt: number;
  connected: boolean;
  user: string;
}

/** 새 짝 코드와 QR에 담을 내용(POST /api/phone/pairing) */
export interface DeskPhonePairing {
  payload: string;
  expiresAt: number;
}

/** 체크포인트 하나의 근거(studio의 checkpoint-evidence.ts, #1983) */
export interface StageEvidenceView {
  stage: string;
  result: 'passed' | 'failed' | 'not_run' | 'no_record';
  fromCommit?: boolean;
  checks: Array<{ name: string; ok: boolean; attempts: number; evidence: string[]; detail: string[]; loadMs?: number; durationMs?: number; command?: string[] }>;
  lines: string[];
  durationMs?: number;
}

export interface CheckpointEvidenceView {
  sha: string;
  record: 'gate' | 'partial' | 'none' | 'no_gate';
  stages: StageEvidenceView[];
  /** 걸린 시간을 남긴 기록이다(#1997) */
  timed?: boolean;
}
