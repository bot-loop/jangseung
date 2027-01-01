import { spawn } from 'node:child_process';
import { randomBytes, randomUUID, timingSafeEqual } from 'node:crypto';
import { realpathSync, statSync } from 'node:fs';
import type { Server } from 'node:http';
import { cp, lstat, open, readdir, readFile, realpath, stat } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import { z } from 'zod';
import { experimentalEnabled, AssumptionSchema, attachResults, buildAddTestPrefill, buildAllMustHavesPrefill, buildFixTestPrefill, buildPrReviewExternalContext, buildPrReviewResolvedContext, buildPullRequest, buildRequirementsAddendum, buildRequirementWorkPrefill, buildReviewRequirementsContext, buildReviewResolutionComment, buildTestRunPlan, reportRootsForIncludes, canCreatePullRequest, captureBaselines, alignScenarioIds, carryForwardRequirementRevision, CheckpointError, CheckpointStore, compareUrl, computeRequirementStatus, countByStatus, createPullRequest, generateCommitSubject, DatabaseBranches, describeDatabaseState, detectRunner, diffFilePaths, discardRevisionIfNeverSaved, discoverTestsInFile, extractDiffReferencedNames, extractImplementsTrailers, extractRequirementIdsWithSuites, extractRequirementMentions, findMentionedIds, fetchIssue, fetchPullRequestDetail, findCheckpointMentions, findGateCheckMentions, findUnexecutedTests, findUnverifiedScenarioIds, flattenDiscoveredFile, formatVerifyTrailer, isBlockingFinding, isDocCheckpointPath, isInScope, isLikelyTestFile, listIssues, ManualStepItemSchema, MAX_ASSUMPTIONS, MAX_MANUAL_STEPS, MAX_REQUIREMENTS, mergeManagedPullRequestBody, parseJestLikeJson, parseJUnitXml, parsePullRequestNumber, parseRemote, parseRequirementsMarkdown, partitionManualSteps, planAskFromClient, postComment, PR_REVIEW_EXTERNAL_CONTEXT_MAX_FILES, REQUIREMENTS_FILE, describeVerificationTamper, diffVerificationRecords, hasVerificationTamper, restoreVerificationRecords, RequirementSchema, requirementConfidence, requirementVerificationSource, reviseRequirementIfChanged, runnerLabel, updatePullRequestBody, scanTestFilesForRequirementId, serializeRequirementsMarkdown, splitCollectedReports, summarizeCoverage, preflightClaudeCode, preflightCodex, preflightCommandCode, preflightOpenCode, preflightGemini, pullRequestImpactFor, RemoteConflictError, reviewIndependence, scopedExecutionPolicy, maxTurnsFor, restartServicesFor, classifyTask, verifyChanges, workflowStages, WORKFLOW_TRAILER, readProjectFileSync, removeNoFollowInside, Workspace, baselineFromCheckpoints, ChangeTracker, createToolResultCache, executeTool, fetchContract, gatewayToolSpecs, runBoardMcpTool, rejectedChangeFeedback, serialQueue, StagedMismatchError, HeadMovedError, terminalGatewayNote, VerificationGate, type GateOutcome, type HookInput, type ToolContext, type ToolOutcome, buildDocSummary, buildProjectStatus, DOCS_README_PATH, ROADMAP_PATH, type ProjectStatusInput, type ProjectStatusView, type AgentEvent, type AgentResult, type AgentUsage, type BaseStatus, type BoardAccess, type BoardMcpToolSpec, type CheckpointRef, type Checkpoint, type DatabaseState, type DiscardBackup, type DocEvidence, type Effort, type GateCheckResult, type GitAuthor, type ImplementedRequirementRef, type ManualVerification, type MatrixTestRunRow, type ModelAsk, type ModelClient, type PullRequestDraft, type PullRequestTarget, type ReferencedFile, type Recommendation, type RemoteLocation, type Requirement, type RequirementCoverage, type RequirementDiffEntry, type RequirementEvidence, type RequirementStatus, type RepositoryInfo, type RunMetrics, type ParsedTestCase, type ParsedTestRun, type RemoteSyncResult, type Runner, type ScannedFile, type ServiceCheck, type SessionCommit, type VerificationReport, type SelfCheckMode, type TestFramework, type TestRow, type TestRunEvidence, type WorkflowCheck, lintRequirement, requirementIsReady, requirementsReadyBadge, type RequirementLintWarning, apiKeyEnvName, keylessLocal, type ModelProfile, isProtectedPath, type AutoTier, type SecretFinder } from '@jangseung/agent';
import {
  commandCodeConfigPathBlocked,
  geminiConfigPathBlocked,
  openCodeConfigPathBlocked,
  describeSnapshotEvent,
  providerFromEnv,
  resolveSecrets,
  SandboxError,
  type EvaluationAssetContent,
  type FileChange,
  type Sandbox,
  type ServiceStatusEvent,
  type StartOptions,
} from '@jangseung/sandbox';
import { dependentsOf, loadProject, SpecError, SPEC_FILE, type LoadedProject, type WorkflowPageCheck } from '@jangseung/spec';
import { skipAlreadySeen } from '@/lib/logs';
import { serviceNotReadyMessage, storedResultNotice } from '@/lib/test-run-state';
import {
  buildSubmissionChecklist,
  formatSubmissionScore,
  matchAcceptanceAgainstDocs,
  type ChecklistService,
  type ChecklistStatus,
  type ChecklistTestEvidence,
  type DocMatchSource,
  type SubmissionReport,
} from '@/lib/submission-checklist';
import {
  addTokens,
  describeWindow,
  formatTokenCount,
  parseTokenLimit,
  totalTokens,
} from '@/lib/usage';
import type {
  LiveChangeFile,
  LiveChanges,
  ExportPreview,
  ExportResult,
  RepositoryView,
  ReviewRoundView,
  MergePreviewEntry,
  ReverifyRecord,
  ReviewStateView,
  SessionMode,
  SessionSnapshot,
  SessionSummary,
  StudioEvent,
  WorkspaceKind,
} from '@/lib/studio-events';
import {
  REVERIFY_LIMIT,
} from '@/lib/studio-events';
import { advanceSandboxLink, newSandboxLinkTracker, sameSandboxLink, type SandboxProbe } from '@/lib/sandbox-link';
import { cleanSessionLabel, sessionLabelProblem } from '@/lib/session-label';
import { authConfig, PREVIEW_COOKIE, signPreviewGrant, verifyPreviewGrant } from './auth';
import { buildCheckpointEvidence, evidenceCleaner, evidencePlaces, type CheckpointEvidence } from './checkpoint-evidence';
import { CHECKPOINT_SECRETS_UNKNOWN, GATE_SECRETS_UNKNOWN, resumeSecretFinder, SECRETS_UNREDACTED_NOTICE, secretSpecStamp, sessionSecretFinder, stampUnreadable, type SessionSecretFinder } from './checkpoint-secrets';
import { readRevocations } from './auth-state';
import { resolveArtifact, saveArtifact } from './artifacts';
import { servicesWithPassedGateTests, type DeclaredGateTest } from './gate-test-evidence';
import { claudeCodeAsk } from './claude-code-ask';
import { modelFamily } from './model-family';
import { hasWatch, liveWatchViolation, verifyWatch } from './session-terminal-watch';
import { settleDraftStops } from './session-terminal-draft';
import { removeScrollbackFile, settleScrollbackStops, terminalScrollbackFile } from './session-terminal-scrollback';
import { disposeSessionTerminal, interruptSessionTerminal, noteSessionTerminalCli, removeTerminalLeftovers, reviewFixBlockReason, sessionTerminalCliAlive, sessionTerminalInputState, sessionTerminalMode, startupCheckAnswer, terminalPause, warnSessionTerminal, writeSessionTerminal, type TerminalPause } from './session-terminal';
import { terminalPasteText } from '../terminal';
import { chooseTerminalAutoModel, isAutoModel, restoreAutoTier } from './terminal-auto-model';
import { routingQuota, usageLimits } from './usage-limits';
import { closeSessionGateway, ensureSessionGateway, type TerminalGatewayHandlers } from './terminal-gateway';
import type { TokenPricing } from './token-report';
import { createCodexRolloutReader } from './codex-rollout-context';
import { revertedText } from './revert-outcome';
import {
  apiErrorKind,
  assembleTerminalResult,
  attemptsExhaustedSummary,
  checkpointBody,
  checkpointTrailers,
  cliEndedReason as cliEndedReasonOf,
  deadlineReasonOf,
  doneTestsFeedback,
  gitRealignFailureReason,
  gitRealignNotice,
  gitRealignRestoredReason,
  gitRealignUnrestorableMessage,
  hookMessage,
  landedPlan,
  limitAbortMessage,
  pretoolDenyText,
  TERMINAL_TEXTS,
  terminalStallMessage,
} from './session-text';
import {
  alignedAfterAction,
  dbRestoreBase,
  decideInitialMemory,
  decideRealign,
  decideRemember,
  describeRestoreReason,
  KEPT_UNKNOWN,
  mergeKept,
  planRevert,
  rememberAfterRevert,
  restoreKept,
  revertNeedsRealign,
  revertTail,
  splitLocalEdits,
  type Aligned,
  type RestoreReason,
} from './session-git-realign';
import { limitWaitView, startLimitWait, terminalLimitWaitMs, withLimitWait } from './session-limit-wait';
import { classifyPrompt, isReadOnlyPrompt, isReadToolFor, readOnlyAfterWork, terminalToolFilePaths } from './session-terminal-classify';
import { decidePreTool, decidePrompt, takesCheckChanges, type PreToolDeny, type PreToolFacts, type TerminalLimit } from './session-terminal-prompt';
import {
  decideAfterCheckpoint,
  decideGateOutcome,
  decideTurnEnd,
  type CardCheck,
  type FingerprintCheck,
  type GitCheck,
  type TurnEndFacts,
  type UnchangedCheck,
} from './session-terminal-turn-end';
import {
  decideGateStage,
  decideSaveFailure,
  decideTurnEndError,
  gateDeadlineMs,
  savingAccepts,
  shouldReattach,
  type GateStageFacts,
  type GateStageStep,
  type Landed,
  type SaveFailureKind,
} from './session-terminal-turn-end-rest';
import { createPendingCountCache } from './session-pending-count';
import { changeSizeNotice, changeSizeView, measureChangeSize, type ChangeSizeView } from './session-change-size';
import { exhaustReasonSuffix } from './session-gate-exhaust-reason';
import { gateRepeatNotice, gateRepeatView, stepGateRepeat, type GateRepeatState, type GateRepeatView } from './session-gate-repeat';
import { isInterruptInput } from './session-terminal-interrupt';
import { decideSilence, decideStall, decideUsage, EARLY_USAGE_MS, LATE_USAGE_MS, stallIntervalMs } from './session-terminal-usage';
import { beginTerminalClose, cliEnded, retryRoute, runTerminalClose, terminalRunClosed, terminalRunOpen, turnFailed, violationRoute, type CloseActions } from './session-terminal-close';
import { activityLog, activityView, cleanModelName, clearActivityLog, clearPermission, newTerminalActivity, noteActivityHook, noteActivityPing, noteCliEnded, notePermission, noteStatusline, noteToolDenied, noteToolUse, noteTurnEnded, noteTurnStarted, notificationMessage, permissionMessage, type ActivityLogView, type TerminalActivity, type TerminalActivityView } from './terminal-activity';
import { agentRows, capabilitiesOf, newAgentLedger, noteAgentSignal, noteAgentUsage, restoreAgentLedger, serializeAgentLedger, type AgentCapabilities, type TerminalAgentLedger, type TerminalAgentRow, type TerminalAgentState } from './terminal-agents';
import { decideTurnLimit, modelCallsFromOtlp, usageUnverifiable, type ModelCall } from './session-terminal-telemetry';
import { agentSignalsFromOtlp, type ApiRequestUsage } from './terminal-telemetry';
import type { TaskCardDone } from './task-cards';
import { planTaskProblems, type PlanTaskChecks } from './plan-task-checks';
import {
  AGENT_HOOK_EVENTS,
  agentCleanupCommand,
  isResumableConversation,
  type AgentGatewayAddress,
  type AgentSelfProxy,
  type HostCliKind,
} from '@jangseung/sandbox';
import { issueModelProxyToken } from './model-proxy';
import { modelProxyReady, modelProxyResolution, type ModelProxyConfig } from './model-proxy-config';
import { ensureModelProxyListener, modelProxyContainerUrl } from './model-proxy-listener';
import { closeAllServicePreviewProxies, closeServicePreviewProxies, ensureServicePreviewProxy } from './service-preview-proxy';
import { cachedRepositoryToken, localFolderAllowed, resolveRepositoryToken } from './repo-token';
import { measureRealFolder, readPinnedFolder, writePinnedFolder } from './local-folder-pin';
import { commandCodeTerminalReason, geminiTerminalReason, openCodeTerminalReason, sessionTerminalAllowed, terminalClosedMessage, terminalHomeUser } from './terminal-allowed';
import { noteModReloading, noteModStarted } from './session-terminal-mod';
import { collectHumanResolvedFindings, runReviewRounds, type ReviewFixResult, type ReviewRoundDeps } from './review-round';
import { walkFiles } from './code-files';
import { readServicePackageJson, serviceHasPomXml, walkServiceAndIncludedTestFiles } from './test-files';
import { CONTAINER_WORKSPACE_ROOT } from './project-detect';
import { spendStore } from './spend-state';
import { userTokens } from './usage-state';
import { advanceStage, userUsedTokens, type StageMemory } from './token-limit-stages';
import { chargeUserUsage, judgeLimits, judgeRunLimits, newLedger, retryUserUsage, userLimitSetting, type RunLedger } from './session-limits';
import { clientForModel, modelById, routingDecision } from './model-registry';
import { recordObservation } from './model-observations';
import {
  publishedIssueNumbers,
  publishedTrackingIssue,
  refreshTrackingIssueBody,
  REQUIREMENT_ISSUES_FILE,
  syncRequirementIssueStatus,
  type RequirementIssuesContext,
  type RequirementSyncEvidence,
  type RequirementSyncResult,
  issueSyncFailureNotice,
} from './requirement-issues';
import { isSelectableEffort, isSelectableModel, listSelectableModels, type ModelPickerView } from './model-picker';
import { rememberProjectEffortDefault, rememberProjectModelDefault } from './model-defaults';
import { accountProcessEnv, findAiAccount, resolveSessionAccount } from './ai-accounts';
import { describe, StudioError } from './errors';
import { assertDeletable, assertResumableHome, planRecovery, removeSessionHome } from './session-lifecycle';
import { execSurfaceChange, sourceFolderTrusted, trustSessionFolder, untrustSessionFolders } from './claude-trust';
import { SessionLife, SessionRegistry, type StatusChange } from './session-status';
import { runCreate } from './session-create';
import { isDeniedPath, watchProjectFiles, type FileWatcher } from './file-watch';
import { ACCESS_PATH, createPreviewGateway, previewHost, safePreviewPath, type PreviewAccess, type PreviewTarget } from './preview-gateway';
import { findProject } from './projects';
import { mergeRestoreNotice, parseRestoreNotice, restoreNoticeText, type RestoreNotice } from './restore-notice';
import { generatedFilePaths, overlayGeneratedFiles } from './project-registry';
import { notifyAgentsChanged, pulseAfterCalls } from './agents-pulse';
import { forgetPeer, MergePreviewBook, previewAfterCheckpoint, type PreviewParty } from './merge-preview';
import { SessionRecord } from './session-record';
import { SessionPersist } from './session-persist';
import { computeOffServices, serviceSelectionFor, serviceSelectionStateDir, writeServiceSelection } from './service-selection';
import {
  archivedSnapshot,
  closeUnfinished,
  readStoredSessions,
  storedShapeError,
  sessionFile,
  splitPersisted,
  stateDirOf,
  writeSidecar,
  writeStoredSession,
  type PersistedBody,
  type RememberedGit,
  type StoredSession,
} from './session-store';
import { sessionsRoot } from './sessions-root';
import { readEnv } from '@jangseung/spec/env';

type Listener = (event: StudioEvent) => void;

/** 처리 중인 에이전트 요청 */
interface ActiveRun {
  id: string;
  /** 수명 코어의 점유 표(ADR-207). 이 실행이 잡은 점유를 이 표로만 푼다 */
  ticket: number;
  /** 요청을 시작한 시각(ISO). 관제 화면이 진행 시간을 잰다 */
  startedAt: string;
  /** 사용자가 요청을 취소하면 abort한다. 에이전트가 끝나 체크포인트를 남기기 시작하면 세션에서 떼어 더는 취소를 받지 않는다 */
  cancel: AbortController;
  /** 요청을 시작할 때의 세션 토큰 합계 */
  baseTokens?: AgentUsage;
  tokens: AgentUsage;
  /**
   * 이 실행의 턴 사용량(turn_usage)을 필드별로 모은 값(#1272). 한도 판정의 하한이다: 서브에이전트 사용량이 빠지고 출력 토큰이 덜 잡힐 수 있어
   * 실제(tokens 이벤트)보다 작거나 같다. 실행마다 0에서 시작한다. 판정에만 쓰고, 기록은 tokens 이벤트가 오지 않은 채 실행이 끝날 때 `reconcileTurnUsage`가 한 번 맞춘다
   */
  turnUsage?: AgentUsage;
  /** 요청을 보낸 사람. 사용량을 세션을 만든 사람이 아니라 이 사람에게 붙인다 */
  by?: string;
  /** 이미 이 사람 몫으로 더한 양. 토큰 이벤트는 실행 누적값을 주므로 늘어난 만큼만 더한다 */
  charged?: AgentUsage;
  /** 이 실행이 사람 몫에 더하려 한 양과 파일에 쓰기가 끝난 양(ADR-209). 한도 판정이 파일 합계에서 저장한 몫을 빼고 누적을 더한다 */
  userLedger?: RunLedger;
  /** 요청을 멈춘 이유. 사용자가 취소했거나 토큰 한도에 도달했다 */
  stopReason?: 'user' | 'budget';
  /** 에이전트의 질문이 걸려 있을 때 온 요청이다(그 질문에 대한 답). 답의 첫 문장은 체크포인트 제목으로 쓰지 않는다 */
  answersQuestion?: boolean;
  /** 한도로 멈췄을 때 어느 한도인지. `usage_unreadable`은 사람별 사용량 파일을 읽을 수 없어 한도를 판정하지 못했다는 뜻이다 */
  limitKind?: 'session' | 'user' | 'usage_unreadable';
  /** 세션 터미널에서 시작한 실행이면 그 상태(#673). 러너가 아니라 CLI의 훅이 시작과 끝을 알린다 */
  terminal?: TerminalRunState;
  /**
   * 터미널 실행의 CLI가 텔레메트리로 알려 온 사용량 합계(#726). 열린 실행이면 여기에 더해
   * 닫힐 때 run_finished.usage·metrics에 실린다. 열린 실행에 붙지 못한(늦게 온) 것은 run_usage 이벤트로만 남는다
   */
  terminalUsage?: { usage: AgentUsage; usageByModel: Record<string, AgentUsage>; modelCalls: number };
}

/** eager: 세션을 만들 때 샌드박스를 바로 켠다(레인·플릿·벤치·이어서 하기). on-demand: 첫 필요 때 켠다(사람이 만든 일반 세션) */
export type BootMode = 'eager' | 'on-demand';

interface Session {
  snapshot: SessionSnapshot;
  /**
   * 작업 분해가 이 터미널 세션에 붙인 조율 게시판(#1346). 저장하지 않는다 — 서버가 다시 시작되면 사라지고 계획도 그때 interrupted가 된다.
   * access가 undefined면 지금 이 레인에서 도는 작업이 없다(작업 사이). 신원은 access가 고정한다(레인 이름을 도구 인자로 받지 않는다)
   */
  terminalBoard?: TerminalBoard;
  /**
   * 한도 단계 알림(50%·80%)에서 이미 알린 단계의 기억(#1427). 저장하지 않는다 — 서버가 다시 시작되면 비고, 그때는 다음 사용량 소식에서 지금 단계를 한 번 다시 알린다.
   * 알리는 쪽만 읽고 쓴다. 한도를 막는 판정은 이 값을 보지 않는다
   */
  limitStages?: { session?: StageMemory; user?: StageMemory };
  /**
   * 이 세션을 실제로 만든 폴더(`startSession`의 `sessionDir`) 또는 읽어 온 폴더(`readStoredSessions`의 `home`). 지우기와 이어받기는
   * 저장 파일의 경로 글자(`snapshot.workDir`·`stateDir`)가 아니라 이 값으로 폴더를 정한다(ADR-204)
   */
  home: string;
  project: LoadedProject;
  sandbox: Sandbox;
  /**
   * 샌드박스를 만들 때 값을 넘긴 시크릿 이름(`sandbox.findSecrets`가 찾는 이름, #1862). 체크포인트의 시크릿 찾기는 이 이름 밖의 선언(세션 중에 새로 선언한 것)의 값을 따로 구한다.
   * 없으면 빈 목록으로 읽는다(모든 선언의 값을 다시 구한다: 닫는 쪽)
   */
  heldSecretNames?: readonly string[];
  /**
   * 시크릿 선언을 마지막으로 다시 읽었을 때(`refreshSessionSecrets`, #1879) 작업 복사본 studio.yaml의 지문(장치·inode·크기·시각, 링크와 가리키는 곳 둘 다).
   * 훅·감시·화면 요청은 이 값이 그대로면 다시 읽지 않는다. 기억에만 있다
   */
  secretSpecStamp?: string;
  /** 확인하지 못한 시크릿 선언을 이미 알렸는가(#1879). 확인되면 비운다(다시 모르게 되면 다시 알린다). 기억에만 있다 */
  secretsUnredactedNoticed?: boolean;
  /** 샌드박스를 만든 제공자 이름. 서버가 비정상 종료된 뒤 남은 샌드박스를 정리할 때 쓴다 */
  provider: string;
  /** 원격 미리보기 주소에 넣는 128비트 토큰. 스튜디오에 사용자 인증이 없어 주소를 추측할 수 없게 한다 */
  previewToken: string;
  /** 채팅·상태 이벤트(history)와 로그(logs, 양이 많아 따로 최근 것만 둔다). 새로 연결한 브라우저에 다시 보낸다. Rust가 쥔다(ADR-203) */
  record: SessionRecord;
  listeners: Set<Listener>;
  stop: AbortController;
  /** 세션 상태(Rust 수명 코어, ADR-205). `snapshot.status`·`error`는 이 값의 거울이다: `applyStatus`만 쓴다 */
  life: SessionLife;
  logFollower?: AbortController;
  demoIndex: number;
  checkpoints: CheckpointStore;
  /** 체크포인트마다 저장한 개발용 데이터베이스 상태 */
  databases: DatabaseBranches;
  /** 원본에서 커밋하지 않아 세션에 들어가지 않은 변경 수 */
  sourceDirtyFiles: number;
  /** 원격에 올리는 동안에는 새 요청과 되돌리기를 받지 않는다 */
  exporting: boolean;
  run?: ActiveRun;
  /** 샌드박스를 띄우기 시작한 시각(#961). starting을 벗어나면 지운다 */
  bootingSince?: string;
  /** 터미널의 CLI가 모르는 채 바뀐 사실(실행의 변경을 되돌렸다). 다음 요청의 맥락에 덧붙여 알린다 */
  terminalNotes?: string[];
  /** 사람이 체크포인트로 되돌렸는데 CLI에 아직 알리지 못한 것. 저장한다(restore-notice.ts) */
  restoreNotice?: RestoreNotice;
  /**
   * 감시가 찾은 위반(관문 파일 변조, 훅 없이 뜬 CLI, 이슈 #695). 열린 실행이 없을 때 받으면 여기 담아 두었다가
   * 그 뒤 처음 끝나는 실행을 실패로 닫고 되돌린다. 세션이 멈추면 지운다
   */
  pendingViolation?: string;
  /**
   * 통과한 턴 끝이 체크포인트를 남기는 중인 터미널 실행(ADR-212, S1). 그 사이 실행은 세션에서 떼어져 있어(`session.run`이 없다) 열린 실행이 아니다.
   * 감시가 그 사이 위반을 찾으면 `pendingViolation`으로 미루지 않고 이 실행의 `terminal.violation`에 적는다: 저장이 끝난 직후 그 위반을 본다
   */
  terminalSaving?: ActiveRun & { terminal: TerminalRunState };
  /** 터미널에서 마지막으로 받은 요청 글. 요청의 시작을 알리는 훅 없이 작업이 이어질 때(명령으로 시작한 턴 등) 그 실행의 이름으로 쓴다 */
  terminalLabel?: string;
  /**
   * 턴 끝(stop)이 실행을 닫았다는 표시(#1804). 그 뒤 실행 없이 온 stop은 "닫힌 뒤에도 턴이 이어졌다"는 뜻이라, 그 사이 바뀐 파일을 실행을 새로 열어 게이트에 넣는다
   * (관문 토큰을 가진 에이전트가 도구 안에서 stop을 먼저 보내고 그 뒤에 쓰는 길). 닫힌 실행이 읽기만이었으면 그 약속과 지문을 이어받는다.
   * 다음 실행이 열리면(요청·도구·이 표시를 쓰는 stop) 지운다. 남아 있어도 하는 일은 실행 없는 stop이 바뀐 파일을 한 번 보는 것뿐이다(stop을 막거나 실행을 붙잡지 않는다)
   */
  terminalStopClosed?: { readOnly: boolean; readOnlyAfterWork: boolean; readOnlyFingerprint?: string };
  /** 지금 판정 중인 stop들(#1804). 실행 없는 stop은 이것만 기다린다: 판정 중인 stop이 실행을 닫으면 위 표시를 세운다(다른 줄 서기는 기다리지 않는다) */
  terminalStopJudges?: Set<Promise<unknown>>;
  /**
   * 이 세션의 터미널을 연 적이 있다(`sessionTerminalTarget`이 불렸다). 서버가 작업 폴더에 직접 쓰는 길(`applyServerChanges`)은 이 세션을 받지 않는다:
   * 같은 폴더에 CLI나 사람이 쓸 수 있어 "서버가 쓴 것만 바뀌었다"가 성립하지 않는다. 한 번 서면 이 세션 객체에서는 꺼지지 않는다
   */
  terminalOpened?: boolean;
  /** 서버가 이 세션의 작업 폴더에 쓰고 판정하는 중이다(`applyServerChanges`). 그동안 세션 터미널을 열지 않는다(같은 폴더에 다른 쪽이 쓰지 못하게) */
  serverApplying?: boolean;
  /**
   * 가장 최근에 닫힌 터미널 실행의 시작·끝 시각(#726). CLI의 텔레메트리는 내보내기 주기가 있어 실행이 닫힌 뒤
   * 몇 초 안에 도착할 수 있다. 그때 이 실행에 붙인다(실행이 끝난 뒤 늦게 온 사용량도 그 실행의 몫이다)
   */
  terminalRun?: { runId: string; startedMs: number; endedMs: number };
  /**
   * 이 세션의 터미널 카드 실행 맥락(#B6a). 터미널 도구의 쓰기 검사(terminalToolStarting)와 턴 끝 검사
   * (finishTerminalTurn)가 이 값을 본다. 걸 때 기억한 원래 workflow도 함께 두어 지우면 그 값으로 돌린다
   */
  terminalTaskContext?: TerminalTaskContext & { original: LoadedProject['spec']['workflow'] };
  /** 같은 requestId의 텔레메트리를 두 번 세지 않게 최근 것만 기억한다(#726) */
  seenUsageIds?: Set<string>;
  /**
   * 한도 계산(세션 합계·사람 몫)용 중복 방지(#B5 수정 2차). 실행에 붙지 않은 것도 세므로 귀속용(seenUsageIds)과
   * 별개로 둔다 — 귀속은 붙인 것만 기억하고, 이쪽은 받은 모든 요청 번호를 기억한다
   */
  countedUsageIds?: Set<string>;
  /**
   * 사람 몫에 쓰지 못한 터미널 사용량(ADR-213, U1). 원장(실행)별로 모은다 — 그 몫은 이미 그 원장의 누적에 들어 있으므로 다시 쓸 때 누적은 늘리지 않는다.
   * 다음 터미널 사용량이 올 때 먼저 다시 쓴다. 기억에만 둔다(studio를 다시 띄우면 잃는다)
   */
  ownerUnsaved?: Map<RunLedger | undefined, AgentUsage>;
  /**
   * 이 세션의 터미널 실행이 사용량 소식 끊김으로 판정된 뒤 아직 소식을 받지 못했다(ADR-213, U2). 다음 실행에도 이어져, 실행마다 셈 없는 쓰기를 다시 주지 않는다.
   * 소식(텔레메트리 사용량)이 오면 지운다. 기억에만 둔다
   */
  terminalUsageSilent?: boolean;
  /** 터미널 CLI의 메인·서브에이전트별 사용량과 상태(#843). 화면용이고 기억에만 둔다 */
  agentLedger?: TerminalAgentLedger;
  /** 터미널 CLI가 지금 하는 일·할 일·문맥 창·마지막 답·서브에이전트(#920). 기억에만 둔다(화면용) */
  terminalActivity?: TerminalActivity;
  /** 세션 터미널의 CLI가 훅으로 알려 온 마지막 대화 id와 그 CLI(#872). 스튜디오를 다시 띄운 뒤 터미널을 열 때 이어 붙인다 */
  terminalConversation?: TerminalConversation;
  /**
   * 모델 "자동" 세션에서 앞서 터미널 CLI를 띄울 때 고른 단계(#1842). 다음에 띄울 때 stickiness 입력이 된다(한도 압박일 때만 그 아래로 내린다).
   * 세션 기록에 남겨 스튜디오를 다시 띄워도 이어 쓴다
   */
  terminalAutoTier?: AutoTier;
  /** 지금 떠 있는 터미널 CLI를 "자동"으로 고른 단계로 띄웠으면 그 단계. 터미널 실행의 시작 기록(run_started)의 모델 칸에 싣는다. 기억에만 둔다 */
  terminalAutoLaunch?: AutoTier;
  /**
   * 폴더 신뢰 기록의 결과(ADR-222). 이 컴퓨터 방식 터미널의 claude가 쓰는 복사 모드 세션만 적는다. 기억에만 둔다
   * (스튜디오를 다시 띄우면 비고, 그러면 안내를 보이지 않는다)
   */
  folderTrust?: { recorded: true } | { recorded: false; reason: string; /** 사람이 claude에서 한 번 믿으면 되는 원본 폴더. 다른 까닭이면 없다 */ source?: string };
  /** 에이전트 실행을 시작한 횟수. 테스트 탭 실행이 도는 사이에 에이전트 실행이 있었는지 가리는 데 쓴다(ADR-152) */
  runsStarted?: number;
  /**
   * 샌드박스를 필요할 때 켜는 세션인지(사람이 만든 일반 세션). 켜기 전까지 snapshot.status는 idle이다.
   * 켜는 중에는 bootPromise를 공유해 동시 호출에도 한 번만 켠다
   */
  lazy: boolean;
  /**
   * 마지막으로 켜지 못한 까닭이 샌드박스·도커 쪽(SandboxError.platform)인가(#943). 코드가 원인일 수 있는 실패(서비스가 준비되지 않음 등)는 false다.
   * 검증하려다 켜지 못해 끝난 실행을 플랫폼 실패로 셀지 정한다 — 애매하면 플랫폼 실패로 세지 않는다
   */
  bootPlatformFailure?: boolean;
  bootPromise?: Promise<void>;
  usageTimer?: NodeJS.Timeout;
  /** 터미널 실행의 정체를 보는 타이머(#B5). 열린 터미널 실행이 있을 때만 돌고, 실행이 닫히거나 세션이 멈추면 지운다 */
  terminalStallTimer?: NodeJS.Timeout;
  /** 이 세션에 훅(텔레메트리는 아님)이 온 수. 사람이 끊는 키를 보낸 뒤 1초 동안 훅이 하나도 없었는지 견준다(ADR-304) */
  terminalHookSeq?: number;
  /** 끊는 키 뒤의 정착 대기 타이머(ADR-304). 훅이 오거나 실행이 닫히거나 세션이 멈추면 지운다 */
  terminalInferTimer?: NodeJS.Timeout;
  /** 권한·되묻기 창에 사람이 답한 뒤 창이 닫혔는지 보는 타이머(ADR-387). 훅이 와도 취소하지 않는다 */
  promptAnswerTimer?: NodeJS.Timeout;
  /** 에이전트 도구를 거치지 않은 파일 변경(서비스 안에서 명령이 만든 파일 등)을 코드 화면에 알린다 */
  fileWatcher?: FileWatcher;
  /** 내 폴더에서 새로 만든 폴더를 서비스 컨테이너 안에서 옮겼다 되돌린 시각. 그 이동이 다시 변경 알림으로 오는 것을 거른다 */
  relayed: Map<string, number>;
  /** 진행 중인 변경 알림 전달. 잠깐 쓰는 이름이 체크포인트에 들어가지 않도록 체크포인트를 남기기 전에 기다린다 */
  relaying: Promise<void>;
  /** 마지막으로 대화나 상태가 바뀐 시각. 세션 목록 정렬에 쓴다 */
  updatedAt: string;
  /** 저장 예약과 쓰기 줄(Rust `Persister`, ADR-203 B1b). `emit`이 예약하고 상태가 크게 바뀌는 자리가 바로 쓴다 */
  persist: SessionPersist;
  /**
   * 가장 최근 체크포인트를 만든 실행의 게이트 확인 결과(테스트·화면 확인 등 이름 붙은 확인, AgentResult.checks).
   * "명세" 탭(ADR-079)이 이름에 요구사항 id가 들어간 확인의 통과·실패를 증거로 삼는다. 체크포인트를 남기지 못한
   * 실행(질문·되돌림)에서는 갱신하지 않는다 — "최근 체크포인트"의 결과여야 하기 때문이다
   */
  lastGateChecks?: WorkflowCheck[];
  /**
   * 이 세션이 띄울 compose 서비스 이름(managed·부가 서비스 모두, ADR-083). project.offServices(managed 중 꺼 둔 것)와
   * 함께 쓰인다 — 여기서 뺀 managed 서비스가 project.offServices에 들어간다. 프로젝트별 저장 선택이 없으면 기본값
   * (관리형 + 기댐 닫힘)이다. sandbox.start()에 그대로 넘겨 그 서비스만 compose up한다
   */
  serviceSelection: Set<string>;
  /**
   * "테스트" 탭(ADR-084)이 서비스마다 저장해 둔 마지막 실행 결과. 사람이 직접 돌렸거나(run) 검증 게이트의
   * test 단계가 남긴 보고서를 다시 실행하지 않고 모았을 때(gate) 채운다. 서버를 다시 시작하면 사라진다(체크포인트처럼 영속하지 않는다)
   */
  testResults?: Map<string, StoredTestRun>;
  /**
   * testResults를 사이드카 파일(.git/b-studio/test-results.json)에서 읽어 오는 중(또는 읽은) 약속. 세션
   * 객체가 막 만들어졌을 때(새로 만들거나 이어서 작업할 때)는 비어 있다가 testResults를 처음 찾을 때 한 번만 채운다
   * — 동시에 여러 서비스를 조회해도(Promise.all) 파일을 두 번 읽거나 서로의 결과를 덮어쓰지 않는다
   */
  testResultsLoadPromise?: Promise<void>;
  /** 마지막 체크포인트에 커밋된 요구사항 문서(readTrustedRequirementsDocument의 캐시). sha가 바뀌면 다시 읽는다 */
  committedRequirements?: { sha: string; content: string | undefined };
  /**
   * b-studio가 작업 복사본 밖(세션 저장)에 기억해 두는 Git 상태(이슈 #699): 세션 브랜치, 마지막 체크포인트(HEAD),
   * 원격 주소. 세션을 만들거나 이어서 작업할 때 채우고, b-studio가 스스로 HEAD를 움직이는 자리마다 갱신한다.
   * 이 컴퓨터 방식에서는 에이전트가 작업 복사본의 .git을 고칠 수 있어, 터미널 턴 끝 검사와 올리기·가져오기 전
   * 확인이 이 값과 지금 Git을 견준다
   */
  git?: RememberedGit;
  /**
   * 사람이 한 수정이 아니라 에이전트가 바꿔 검증 없이 남은 파일(내 폴더 세션, ADR-218). 실행이 켜는 중·켜지 못함·되돌리기 실패·멈춤으로 변경을 되돌리지 못한 채 닫히면 그때 바뀌어 있던 파일을 적는다.
   * 다음 요청이 이 파일을 "직접 수정"으로 커밋하지 않고 변경으로 남겨 다음 게이트가 검증한다. 게이트를 지나 체크포인트가 되거나 되돌려지면 지운다. `..`는 모든 파일(읽지 못했거나 실행 도중 멈춤)
   */
  keptAgentChanges?: string[];
  /** 서버가 게이트를 거쳐(Workflow-Passed 트레일러를 남기며) 만든 체크포인트의 커밋 sha들. PR 초안이 이 커밋의 게이트 기록만 읽는다(저장한다) */
  gatedCheckpoints?: string[];
  /** 병합 미리 재생(ADR-267)이 돌고 있다. 도는 사이 새 체크포인트가 생기면 `mergePreviewAgain`을 켜 끝난 뒤 한 번 더 돈다. 기억에만 둔다 */
  mergePreviewBusy?: boolean;
  mergePreviewAgain?: boolean;
  /** 가장 최근에 크기를 센 체크포인트가 알릴 만큼 컸다는 표시(ADR-269). 알림만 하고 기억에만 둔다(서버를 다시 시작하면 없다) */
  changeSize?: ChangeSizeView;
}

/** 서비스 하나의 마지막 테스트 실행 결과 */
export interface StoredTestRun {
  at: string;
  source: 'run' | 'gate';
  runner?: Runner;
  run: ParsedTestRun;
  /** 실행기 자체가 실패했을 때(컴파일 오류 등 보고서를 하나도 남기지 못한 경우)의 원인 요약 */
  error?: string;
  /**
   * 이 실행 시점의 체크포인트(HEAD) SHA. 지금 체크포인트와 같을 때만(그리고 그 뒤 커밋하지 않은 변경이 없을
   * 때만) "올리기 전 점검"의 테스트 항목과 요구사항 증거가 이 실행을 믿을 수 있는 증거로 센다(버그 리포트:
   * 테스트 탭에서 직접 돌린 결과가 증거로 치지 않던 문제). 체크포인트가 하나도 없는 세션이거나, 체크포인트에 없는
   * 변경이 있는 채로 돌린 실행이면 undefined(그 실행은 어느 체크포인트의 증거도 아니다)
   */
  sha?: string;
}

/** 이전 스튜디오 프로세스가 남긴 세션. 샌드박스 없이 기록만 보여 주고, 이어서 작업하면 Session으로 바뀐다 */
interface ArchivedSession {
  /** 이 세션을 읽어 온 폴더. `Session.home`과 같은 뜻이다 */
  home: string;
  /** 저장한 상태. history는 `record`(Rust)가 쥔다 */
  data: PersistedBody;
  snapshot: SessionSnapshot;
  /** 기록. 보관 세션은 logs가 없다 */
  record: SessionRecord;
  listeners: Set<Listener>;
  /** 남은 샌드박스 정리. 끝난 뒤에 이어서 작업한다 */
  cleanup: Promise<void>;
}

/** docker stats 한 번이 1초 남짓 걸리므로 넉넉히 둔다 */
const USAGE_INTERVAL_MS = 5_000;
/** 시작에 실패했을 때 서비스마다 읽어 둘 마지막 로그 줄 수와 그 읽기에 쓸 시간 */
const FAILURE_LOG_TAIL = 100;
const FAILURE_LOG_TIMEOUT_MS = 10_000;
const GENERATED = /[/\\](node_modules|\.next|build|\.gradle|\.venv)([/\\]|$)/;
const INTERRUPTED_BY_RESTART = '스튜디오 서버가 멈춰 끝내지 못했습니다';
const INTERRUPTED_BY_STOP = '샌드박스를 중지해 끝내지 못했습니다';

// 개발 서버의 HMR로 모듈이 다시 로드돼도 실행 중인 샌드박스를 잃지 않도록 전역에 둔다
interface Store {
  sessions: Map<string, Session>;
  /** 이전 버전 모듈이 만든 전역 객체에는 없을 수 있다 */
  archived?: Map<string, ArchivedSession>;
  /** 이어받는 중인 세션과 내 폴더 세션의 폴더 점유(Rust, ADR-205). 이전 버전 모듈이 만든 전역 객체에는 없을 수 있다 */
  registry?: SessionRegistry;
  recovery?: Promise<void>;
  previewGateway?: Server;
  /** 이미 쓴 미리보기 티켓의 임의 값과 만료 시각 */
  previewTickets?: Map<string, number>;
  cleanupRegistered: boolean;
}
const globalStore = globalThis as typeof globalThis & { __bStudio?: Store };
const store: Store = (globalStore.__bStudio ??= { sessions: new Map(), cleanupRegistered: false });
const archived = (store.archived ??= new Map());
const registry = (store.registry ??= new SessionRegistry());

export function getSnapshot(id: string): SessionSnapshot | undefined {
  return (store.sessions.get(id) ?? archived.get(id))?.snapshot;
}

/** 실행 중이거나 중지된 세션. 최근에 바뀐 것부터 */
export async function listSessions(): Promise<SessionSummary[]> {
  await recoverSessions();
  const summaries = [
    ...[...store.sessions.values()].map((session) => summarize(session.snapshot, session.record, session.updatedAt)),
    ...[...archived.values()].map((entry) => summarize(entry.snapshot, entry.record, entry.data.savedAt)),
  ];
  return summaries.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
}

function summarize(snapshot: SessionSnapshot, record: SessionRecord, updatedAt: string): SessionSummary {
  return {
    id: snapshot.id,
    projectId: snapshot.projectId,
    projectName: snapshot.projectName,
    status: snapshot.status,
    mode: snapshot.mode,
    backend: sessionBackend(snapshot),
    ...(snapshot.accountId ? { accountId: snapshot.accountId } : {}),
    owner: snapshot.owner,
    workspace: snapshot.workspace ?? 'copy',
    checkpoints: snapshot.checkpoints.length,
    lastRequest: record.lastRequest(),
    ...(snapshot.label ? { label: snapshot.label } : {}),
    updatedAt,
  };
}

/** 관제 화면이 세션마다 받는 최근 이벤트 수. 전체 기록을 복사하지 않고 마지막 것만 준다 */
const OVERVIEW_TAIL = 40;

/**
 * 관제 화면용: 세션마다 스냅샷과 최근 이벤트 몇 개만 준다(전체 기록을 복사하지 않는다).
 * 실행 중이면 runningSince(요청 시작 시각)를 함께 준다. 진행 시간과 마지막 활동을 여기서 계산한다.
 */
export async function overviewSessions(): Promise<Array<{ snapshot: SessionSnapshot; recent: StudioEvent[]; updatedAt: string; runningSince?: string; lastRequest?: string }>> {
  await recoverSessions();
  // 마지막 요청은 최근 이벤트에 없을 수 있어(도구 호출이 많으면 잘린다) 전체 기록에서 찾는다(SessionRecord가 한다)
  return [
    ...[...store.sessions.values()].map((session) => ({
      snapshot: session.snapshot,
      recent: session.record.tail(OVERVIEW_TAIL),
      lastRequest: session.record.lastRequest(),
      updatedAt: session.updatedAt,
      ...(session.run ? { runningSince: session.run.startedAt } : {}),
      ...(session.snapshot.status === 'starting' && session.bootingSince ? { bootingSince: session.bootingSince } : {}),
    })),
    ...[...archived.values()].map((entry) => ({ snapshot: entry.snapshot, recent: entry.record.tail(OVERVIEW_TAIL), lastRequest: entry.record.lastRequest(), updatedAt: entry.data.savedAt })),
  ];
}

export async function createSession(
  projectId: string,
  owner: string,
  workspace: WorkspaceKind = 'copy',
  options: {
    modelId?: string;
    effort?: string;
    backend?: string;
    boot?: BootMode;
    extraPageChecks?: readonly WorkflowPageCheck[];
    /**
     * 서버 안에서만 넘긴다(작업 분해 레인·통합, ADR-096). 이 세션의 최신 체크포인트에서 작업 복사본을 시작한다
     * (원본 세션이 로컬 폴더이거나 git 저장소가 아니면 조용히 무시하고 지금처럼 프로젝트 원본에서 시작한다)
     */
    seedFromSessionId?: string;
    /**
     * 서버 안에서만 넘긴다(명세 파일 계획을 이어서 돌릴 때, #2047). 적어 둔 작업 폴더의 이 커밋에서 시작한다.
     * `seedFromSessionId`와 달리 세션이 기억에 없어도 되고, 그 커밋에서 시작하지 못하면 원본으로 돌아가지 않고 실패한다
     */
    seedFromCheckpoint?: { workDir: string; sha: string };
    /** 이 세션에 쓸 AI 계정(#885). 없거나 기본 계정이면 지금처럼 CLI의 기본 설정 폴더다. 목록에 없거나 다른 CLI의 계정이면 400 */
    accountId?: string;
  } = {},
): Promise<SessionSnapshot> {
  const mode = sessionMode();
  // 요청이 백엔드를 고르면 허용 목록에서만 받는다. 없으면 서버 모드라 지금과 같다
  const backend = resolveSessionBackend(options.backend);
  const account = await resolveSessionAccount(options.accountId, backend);
  const tokenLimit = sessionTokenLimit();
  const preview = previewConfig();
  if (workspace === 'local') assertLocalFolderAllowed();
  const source = await findProject(projectId);
  if (!source) throw new StudioError(404, '프로젝트를 찾을 수 없습니다');
  // 이전 프로세스가 남긴 샌드박스를 먼저 정리해 새 세션과 자원을 다투지 않게 한다
  await recoverSessions();
  const release = workspace === 'local' ? claimFolder(source.root) : undefined;
  try {
    // 기본은 eager(지금과 같다). 사람이 만든 일반 세션의 라우트만 on-demand를 넘긴다
    const boot = options.boot ?? 'eager';
    const seed = options.seedFromCheckpoint ?? (options.seedFromSessionId ? await resolveSessionSeed(options.seedFromSessionId) : undefined);
    return await startSession({
      projectId,
      owner,
      workspace,
      source,
      mode,
      backend,
      boot,
      tokenLimit,
      preview,
      modelId: options.modelId,
      effort: options.effort,
      extraPageChecks: options.extraPageChecks,
      seed,
      ...(account ? { accountId: account.id } : {}),
    });
  } finally {
    // 세션을 만든 뒤에는 실행 중인 세션 목록이 같은 폴더를 막는다
    release?.();
  }
}

/**
 * 작업 분해(레인·통합)가 세션에서 시작할 때(ADR-096) 그 세션의 작업 복사본 경로와 최신 체크포인트 sha를 찾는다.
 * 로컬 폴더 세션은 체크포인트가 사용자 폴더 밖 별도 git(gitDir)에 있어 평범한 clone 원본으로 쓸 수 없고,
 * 원본이 git 저장소가 아닌 세션은 기준 브랜치·원격 메타가 없어 복제해도 의미가 없다 — 두 경우 모두 undefined를 돌려줘
 * 부르는 쪽이 지금처럼 프로젝트 원본에서 새로 시작하게 한다(세션이 이미 사라졌어도 마찬가지로 안전하게 건너뛴다).
 */
async function resolveSessionSeed(sessionId: string): Promise<{ workDir: string; sha: string } | undefined> {
  try {
    const session = requireSession(sessionId);
    if (session.snapshot.workspace === 'local') return undefined;
    const info = await session.checkpoints.repository();
    if (!info) return undefined;
    // 분해 시점에 아직 체크포인트로 남기지 않은 문서(요구사항 저장 등)가 있으면 레인·통합이 시작하기 전에 먼저
    // 남긴다 — 그래야 요구사항·이슈 번호·발행 기록이 레인·통합 세션에도 실린다. createTaskPlan이 이미 한 번
    // 남기지만(ADR-096), 다른 경로로 seedFromSessionId를 넘길 수도 있어 여기서도 한 번 더 안전망을 둔다
    // (이미 커밋했으면 pendingFiles가 비어 있어 아무것도 하지 않는다)
    await commitPendingWorkingCopyDocs(sessionId, 'docs: 나눠서 병렬로 하기 전에 문서를 정리한다').catch((error: unknown) => {
      console.error(`[b-studio] 세션 ${sessionId}의 분해 전 문서 체크포인트를 남기지 못했습니다`, error);
    });
    const sha = session.snapshot.checkpoints[0]?.sha;
    return sha ? { workDir: session.snapshot.workDir, sha } : undefined;
  } catch {
    return undefined;
  }
}

async function startSession({
  projectId,
  owner,
  workspace,
  source,
  mode,
  backend,
  boot,
  tokenLimit,
  preview,
  modelId,
  effort,
  extraPageChecks,
  seed,
  accountId,
}: {
  projectId: string;
  owner: string;
  workspace: WorkspaceKind;
  source: LoadedProject;
  /** 세션을 만들 때의 서버 모드(JANGSEUNG_MODE). 화면·레거시 호환용으로 남긴다 */
  mode: SessionMode;
  /** 이 세션이 실제로 쓰는 백엔드. 실행 경로가 이 값을 본다 */
  backend: SessionMode;
  boot: BootMode;
  tokenLimit: number | undefined;
  preview: PreviewConfig | undefined;
  modelId?: string;
  /** 새 세션의 노력 단계 기본값(model-defaults.ts에 기억된 값). 고른 적이 없으면 없다 */
  effort?: string;
  /** 이 세션에만 덧붙일 pageChecks(작업 분해 통합 게이트). HTTP 라우트는 넘기지 않는다 */
  extraPageChecks?: readonly WorkflowPageCheck[];
  /** 작업 분해 레인·통합이 다른 세션의 체크포인트에서 시작할 때(ADR-096). resolveSessionSeed가 만든다 */
  seed?: { workDir: string; sha: string };
  /** 기본이 아닌 AI 계정(#885). createSession이 확인한 것이다 */
  accountId?: string;
}): Promise<SessionSnapshot> {
  const id = randomUUID().slice(0, 8);
  const root = sessionsRoot();
  const sessionDir = path.join(root, `${projectId}-${id}`);
  // 지연 기동 세션은 샌드박스를 켜지 않고 idle로 둔다
  const lazy = boot === 'on-demand';

  // 게이트를 통과한 변경만 남기고 실패한 변경은 되돌리기 위해 작업 폴더의 시작 상태를 체크포인트로 둔다
  const author = gitAuthor();
  let workDir = sessionDir;
  let stateDir: string | undefined;
  let checkpoints!: CheckpointStore;
  let firstCheckpoint!: Checkpoint;
  let sourceDirtyFiles = 0;
  let project!: LoadedProject;
  let repository: RepositoryView | undefined;
  let serviceSelection!: Set<string>;
  let addedServices: string[] = [];
  let provider!: ReturnType<typeof providerFromEnv>;
  let initialAssets: EvaluationAssetContent[] = [];
  let sandbox!: Session['sandbox'];
  let heldSecretNames: string[] = [];
  let session!: Session;
  // 이 호출이 맵·레지스트리에 넣은 것만 치우려고 넣은 만큼만 표시한다(같은 id의 다른 세션을 빼지 않는다)
  let inMap = false;
  let inRegistry = false;
  // 폴더 신뢰를 적으려 했는가. 만들다 실패하면 적은 것을 지운다
  let trustAttempted = false;

  // 순서와 실패 처리는 Rust 수명 코어가 정한다(ADR-206). 각 단계는 아래 콜백이다. 세션 폴더는 코어가 배타적으로 만들고, 만들다 실패하면
  // 끝낸 단계를 거꾸로 치운다(이 호출이 만든 샌드박스·맵 항목·세션 폴더만). 원래 오류는 그대로 던진다
  await runCreate(
    { root, home: sessionDir, sessionId: id, ...(workspace === 'local' ? { userDir: source.root } : {}) },
    {
      // 아무것도 만들기 전에 거절할 것을 먼저 본다
      validate_start: () => {
        // 같은 id의 세션이 이미 있으면 덮어쓰지 않는다(8자 id가 겹치는 일은 드물지만 겹치면 다른 세션을 잃는다)
        if (store.sessions.has(id) || archived.has(id)) throw new StudioError(500, `세션 id가 이미 쓰이고 있어 만들지 않았습니다: ${id}`);
      },
      prepare_workdir: async () => {
        if (workspace === 'local') {
          // 사용자의 폴더에서 바로 작업해 IDE의 수정과 에이전트의 수정이 같은 파일에 반영되게 한다.
          // 체크포인트 저장소와 세션 상태는 사용자 폴더의 .git과 섞이지 않게 세션 폴더에 둔다
          workDir = source.root;
          stateDir = sessionDir;
          // pinWorkTree: 만들 때 폴더의 실제 경로를 기억해, 자리가 링크·파일로 바뀌면 되돌리기·버리기가 그 너머를 건드리지 않는다(#1885).
          // 이어서 작업할 때 다시 재지 않도록 같은 값을 상태 폴더에 남긴다
          const pinnedReal = await measureRealFolder(workDir);
          checkpoints = new CheckpointStore(workDir, { author, gitDir: path.join(stateDir, '.git'), pinWorkTree: { real: pinnedReal } });
          firstCheckpoint = await checkpoints.init('세션 시작 (내 폴더)');
          if (pinnedReal !== null) await writePinnedFolder(stateDir, pinnedReal);
          return;
        }
        // 에이전트가 원본을 바꾸지 않도록 세션마다 작업 복사본을 만든다. Docker가 마운트할 수 있는 홈 아래에 둔다(세션 폴더는 코어가 이미 만들었다)
        // 모노레포 하위 폴더 프로젝트는 studio.yaml에서 켰을 때만 상위 저장소를 복제한다
        const allowSubfolder = source.spec.repository?.monorepo === true;
        if (seed) {
          // 작업 분해 레인·통합(ADR-096): 프로젝트 원본이 아니라 그 세션의 작업 복사본에서, 그 세션의 최신 체크포인트
          // sha로 시작한다. 기준 브랜치·원격은 그 세션이 이미 기록해 둔 값을 그대로 물려받는다(inspectSource가 읽는다)
          const cloned = await CheckpointStore.clone(seed.workDir, workDir, {
            branch: sessionBranchName(projectId, id),
            author,
            allowSubfolder,
            ref: seed.sha,
            excludedFiles: generatedFilePaths,
          });
          checkpoints = cloned.store;
          firstCheckpoint = cloned.start;
          sourceDirtyFiles = cloned.source.dirtyFiles;
          await overlayGeneratedFiles(source.root, await checkpoints.projectRoot(), workDir);
          // 체크포인트가 만들어진 뒤에 끼워 넣은 파일이라, 세션 시작 체크포인트의 생성 파일 스냅샷을 여기서 따로 맞춘다(도그푸딩 마찰 127)
          await checkpoints.refreshExcludedSnapshot(firstCheckpoint.sha);
        } else if (await CheckpointStore.inspectSource(source.root, { allowSubfolder })) {
          // 원본이 Git 저장소면 커밋된 상태를 복제해 세션 브랜치에서 작업한다. 체크포인트가 곧 원격에 올릴 커밋이 된다
          const cloned = await CheckpointStore.clone(source.root, workDir, {
            branch: sessionBranchName(projectId, id),
            author,
            allowSubfolder,
            excludedFiles: generatedFilePaths,
          });
          checkpoints = cloned.store;
          firstCheckpoint = cloned.start;
          sourceDirtyFiles = cloned.source.dirtyFiles;
          // 폴더 열기로 등록한 프로젝트(ADR-067)는 b-studio가 만든 설정 파일이 커밋돼 있지 않아 복제에 빠진다. 복사본에 넣고 추적에서 뺀다
          await overlayGeneratedFiles(source.root, await checkpoints.projectRoot(), workDir);
          await checkpoints.refreshExcludedSnapshot(firstCheckpoint.sha);
        } else {
          await cp(source.root, workDir, { recursive: true, filter: (file) => !GENERATED.test(file) });
          checkpoints = new CheckpointStore(workDir, { author });
          firstCheckpoint = await checkpoints.init('세션 시작');
        }
      },
      load_project: async () => {
        project = await loadProject(await checkpoints.projectRoot());
        // 이 세션에만 pageChecks를 덧붙인다(작업 분해 통합 게이트). 프로젝트 객체는 세션마다 새로 읽으므로 다른 세션·레인에는 새지 않는다
        if (extraPageChecks && extraPageChecks.length > 0) {
          project.spec.workflow = { ...project.spec.workflow, pageChecks: [...(project.spec.workflow?.pageChecks ?? []), ...extraPageChecks] };
        }
      },
      // CLI 백엔드는 샌드박스를 띄우기 전에 로그인을 확인한다. 실패하면 세션을 만들지 않고 이유를 돌려준다
      check_backend_ready: () => assertBackendReady(backend, project.root),
      describe_repository: async () => {
        repository = await describeRepository(checkpoints, sourceDirtyFiles);
      },
      // 이 프로젝트에서 띄울 서비스를 정한다(ADR-083). 저장한 선택이 없으면 기본값(관리형 + 기댐 닫힘)이다
      select_services: async () => {
        ({ selected: serviceSelection, addedServices } = await resolveServiceSelection(project, projectId));
      },
      // 샌드박스를 만들 때 평가 자산 자리의 종류와 첫 내용을 마지막 체크포인트의 판으로 정한다(#745). 작업 복사본의 지금 모습을 보면
      // 에이전트가 종류를 바꿔 컨테이너가 붙잡은 자리와 b-studio가 쓰는 자리가 갈린다. 꺼내지 못하면 세션을 만들지 않는다
      prepare_evaluation_assets: async () => {
        // 시크릿 값은 스튜디오 서버의 환경 변수나 시크릿 파일에서만 읽는다 (복제한 작업 폴더에서는 읽지 않는다)
        provider = providerFromEnv();
        try {
          initialAssets = await evaluationAssetContents(checkpoints, project.spec.workflow?.evaluationAssets ?? [], firstCheckpoint.sha);
        } catch (error) {
          throw new StudioError(500, `평가 자산을 준비하지 못해 세션을 만들지 않았습니다: ${describe(error)}`);
        }
      },
      create_sandbox: async () => {
        const secrets = await resolveSecrets(project);
        heldSecretNames = Object.keys(secrets);
        sandbox = await provider.create(project, { secrets, ...(initialAssets.length > 0 ? { evaluationAssets: initialAssets } : {}) });
      },
      register_session: async () => {
        session = newSession({
          home: sessionDir,
          snapshot: {
            id,
            projectId,
            projectName: project.spec.name,
            workDir,
            workspace,
            stateDir,
            // 지연 기동 세션은 샌드박스가 꺼진 채 idle로 시작한다. 서비스도 꺼진 것으로 보여 준다
            status: lazy ? 'idle' : 'starting',
            mode,
            backend,
            ...(accountId ? { accountId } : {}),
            modelId,
            effort: effort as Effort | undefined,
            running: false,
            tokenLimit,
            owner,
            ...projectViews(project, lazy ? 'stopped' : 'starting', project.offServices),
            runtime: provider.isolation,
            checkpoints: [firstCheckpoint],
            repository,
          },
          project,
          sandbox,
          heldSecretNames,
          provider: provider.name,
          checkpoints,
          history: [],
          listeners: new Set(),
          demoIndex: 0,
          sourceDirtyFiles,
          lazy,
          serviceSelection,
          previewToken: randomBytes(16).toString('hex'),
        });

        // 만들기가 도는 사이(복제·샌드박스 만들기는 오래 걸린다)에 같은 id가 생겼으면 덮어쓰지 않는다. 덮어쓰면 그 세션을 잃고 실패했을 때 그 세션을 뺀다
        if (store.sessions.has(id)) throw new StudioError(500, `세션 id가 이미 쓰이고 있어 만들지 않았습니다: ${id}`);
        store.sessions.set(id, session);
        inMap = true;
        registerSession(session);
        inRegistry = true;
        registerCleanup();
        // 복사 모드 세션 폴더를 claude의 폴더 신뢰에 적는다(ADR-222). 던지지 않는다. 끝의 단계가 실패하면 unregister_session이 지운다
        if (workspace !== 'local') {
          trustAttempted = true;
          // 작업 폴더(모노레포면 저장소 루트)와 프로젝트 폴더를 원본의 같은 자리와 짝짓는다. 원본 폴더 = source.root, 그 저장소 루트는 같은 상대 경로만큼 위다
          const up = path.relative(workDir, project.root);
          const sourceTop = up ? path.resolve(source.root, ...up.split(path.sep).map(() => '..')) : source.root;
          await recordFolderTrust(session, seed !== undefined, [
            [workDir, sourceTop],
            [project.root, source.root],
          ]);
        }
      },
      // 세션 브랜치·시작 체크포인트·원격 주소를 작업 복사본 밖에 기억해 둔다(이슈 #699)
      remember_git: async () => {
        session.git = await initialGitMemory(checkpoints);
      },
      start_gateway: () => {
        if (preview) ensurePreviewGateway(preview);
        // 저장된 선택(known) 뒤에 compose에 새로 생긴 부가 서비스를 depends_on과 무관하게 자동으로 켰으면 알린다(도그푸딩 마찰 138, ADR-146)
        if (addedServices.length > 0) {
          emit(session, { type: 'notice', text: `compose에 새로 생긴 부가 서비스를 켰습니다(끄려면 서비스 메뉴에서): ${addedServices.join(', ')}`, at: new Date().toISOString() });
        }
      },
      begin_boot: () => {
        // 기동 도중에 서버가 멈춰도 다음 실행에서 샌드박스를 찾아 정리할 수 있도록 바로 남긴다
        void flushPersist(session);
        // 지연 기동 세션은 여기서 켜지 않는다. 첫 만들기 요청·샌드박스 도구·"지금 켜기"가 켠다
        if (!lazy) session.bootPromise = startBoot(session);
      },
      // 치우기(만들다 실패했을 때, 끝낸 단계만 거꾸로): 이 호출이 만든 것만 치운다
      destroy_sandbox: () => sandbox.destroy(),
      unregister_session: async () => {
        if (trustAttempted) await forgetFolderTrust(session.snapshot, sessionDir);
        // 예약된 저장을 지우고 줄에 선 쓰기가 끝나기를 기다린다. 저장은 폴더를 다시 만들어 쓰므로, 이 뒤에 세션 폴더를 지워도
        // 늦게 온 저장이 지운 폴더에 저장 파일을 다시 남겨 다음 시작 때 유령 세션으로 복구되는 일이 없게 한다
        if (inMap) {
          session.persist.cancel();
          await session.persist.idle();
        }
        if (inRegistry) registry.unregister(id);
        inRegistry = false;
        // 같은 id의 다른 세션을 빼지 않는다
        if (inMap && store.sessions.get(id) === session) store.sessions.delete(id);
        inMap = false;
      },
    },
    (message, undoErrors) => console.error(`[b-studio] ${message}`, undoErrors),
  );
  return session.snapshot;
}

type NewSession = Pick<
  Session,
  | 'snapshot'
  | 'home'
  | 'project'
  | 'sandbox'
  | 'provider'
  | 'previewToken'
  | 'checkpoints'
  | 'listeners'
  | 'demoIndex'
  | 'sourceDirtyFiles'
  | 'lazy'
  | 'serviceSelection'
> &
  Partial<Pick<Session, 'agentLedger' | 'terminalConversation' | 'terminalAutoTier' | 'heldSecretNames'>> & {
    /** 저장해 둔 기록(이어받기). 새 세션이면 빈 목록 */
    history: readonly StudioEvent[];
  };

function newSession({ history, ...fields }: NewSession): Session {
  const record = new SessionRecord({ logs: true, history });
  // 저장할 때 Rust가 이 기록의 history를 끼운다. 콜백은 쓰기를 시작할 때 불려 그때의 세션 상태를 읽는다(아래 `session`은 그 전에 채워진다)
  const persist = new SessionPersist(record, () => persistState(session));
  const session: Session = {
    ...fields,
    record,
    // 덤프는 에이전트 도구가 접근할 수 없고 커밋에도 들어가지 않는 .git 아래에 둔다
    databases: new DatabaseBranches(fields.sandbox, fields.project, path.join(fields.checkpoints.gitDir, 'b-studio', 'databases')),
    stop: new AbortController(),
    life: new SessionLife(fields.snapshot.status === 'idle' ? 'idle' : 'starting'),
    exporting: false,
    relayed: new Map(),
    relaying: Promise.resolve(),
    updatedAt: new Date().toISOString(),
    persist,
  };
  return session;
}

function projectViews(
  project: LoadedProject,
  state: 'starting' | 'stopped' = 'starting',
  offManaged: ReadonlySet<string> = new Set(),
): Pick<SessionSnapshot, 'services' | 'externals' | 'experimental' | 'terminal' | 'terminalMode'> {
  const terminal = sessionTerminalAllowed();
  return {
    // 서버 설정이라 프로젝트와 무관하지만, 화면이 탭을 그릴 때 함께 읽도록 여기서 싣는다(다시 열 때마다 지금 값으로 바뀐다)
    experimental: experimentalEnabled(),
    terminal,
    // 터미널을 쓸 수 있을 때만 방식을 싣는다. 쓸 수 없으면 화면이 터미널을 그리지 않으므로 방식도 알릴 것이 없다
    ...(terminal ? { terminalMode: sessionTerminalMode() } : {}),
    services: project.managed.map(([name, service]) => ({
      name,
      template: service.template,
      preview: service.preview,
      // 지연 기동 세션(idle)은 샌드박스가 꺼져 있으므로 서비스도 꺼진 것으로 시작한다.
      // 서비스 선택(ADR-083)에서 꺼 둔 서비스는 샌드박스가 켜져도 계속 off다(실패가 아니다)
      state: offManaged.has(name) ? 'off' : state,
      hasContract: Boolean(service.contract),
    })),
    externals: (project.external ?? []).map(([name, service]) => ({
      name,
      baseUrl: service.baseUrl,
      access: service.policy.allow
        ? service.policy.allow.map((rule) => `${rule.callers.join(', ')}: ${rule.methods.join('/')} ${rule.paths.join(', ')}`)
        : ['모든 호출자: GET/HEAD'],
      mask: service.policy.mask,
      maskPatterns: service.policy.maskPatterns,
      authenticated: Boolean(service.policy.auth),
    })),
  };
}

/**
 * 이 세션이 띄울 서비스를 정하고, 검증 게이트가 보도록 project.offServices에 남긴다(ADR-083).
 * project는 세션 동안 계속 같은 객체를 쓰므로(체크포인트 복원·되돌리기도 같은 project를 넘겨받는다),
 * 한 번 붙이면 이후의 재시작·검증이 모두 최신 선택을 본다.
 *
 * 저장된 선택이 있으면(saved) known 기준점을 지금 compose 서비스 전체로 다시 저장해 둔다(도그푸딩 마찰 138,
 * ADR-146) — 그래야 다음에 또 새 서비스가 생겼을 때 가려낼 수 있고, 사람이 방금 끈 서비스도 "다음번엔 known"으로
 * 남아 새로 생긴 것으로 잘못 보지 않는다. 저장된 선택이 전혀 없는(isDefault, 아직 아무도 고르지 않은) 프로젝트는
 * 쓰지 않는다 — 사람이 한 번도 서비스 메뉴를 쓴 적 없는 프로젝트에 파일을 미리 만들지 않는다
 */
async function resolveServiceSelection(project: LoadedProject, projectId: string): Promise<{ selected: Set<string>; addedServices: string[] }> {
  const resolved = await serviceSelectionFor(project, projectId);
  const selected = new Set(resolved.selected);
  project.offServices = computeOffServices(project, selected);
  if (!resolved.isDefault) await writeServiceSelection(projectId, resolved.selected, serviceSelectionStateDir(), project.composeServices);
  return { selected, addedServices: resolved.addedServices ?? [] };
}

/** 새 구독자에게 지금 상태와 지금까지의 기록을 보낸 뒤 실시간 이벤트를 전달한다 */
export function subscribe(id: string, listener: Listener): () => void {
  const target = store.sessions.get(id) ?? archived.get(id);
  if (!target) throw new StudioError(404, '세션을 찾을 수 없습니다');
  replay(target, listener);
  target.listeners.add(listener);
  // 이어서 작업하면 같은 Set을 새 세션이 넘겨받으므로 구독 해제도 그대로 동작한다
  return () => target.listeners.delete(listener);
}

function replay(target: Session | ArchivedSession, listener: Listener): void {
  // exported·remote_synced·base_synced·review_round 같은 기록 이벤트는 그 순간 서버가 계산한 값
  // (예: canCreatePullRequest — gh CLI 토큰을 찾았는지)을 그대로 담고 있다. 기록을 재생하면 받는 쪽이
  // 그 옛 값으로 다시 덮어써, 서버가 그사이 다시 계산해 지금 스냅샷엔 맞게 들어 있는 값을 놓칠 수 있다.
  // snapshot부터 보낸 뒤 그 값을 기억해 뒀다가, 기록과 로그를 다 보낸 끝에 다시 한번 맞춰 "마지막 기록 이벤트가
  // 이기는" 문제를 없앤다. 체크포인트 수와 리뷰 라운드도 같은 식으로 통째로 덮어써지므로 함께 맞춘다
  const { repository, checkpoints, review } = target.snapshot;
  listener({ type: 'snapshot', snapshot: target.snapshot });
  for (const event of target.record.history()) listener(event);
  // 보관 세션의 기록은 logs가 없다
  if (target.record.hasLogs()) for (const event of target.record.logs()) listener(event);
  listener({ type: 'snapshot_sync', repository, checkpoints, review });
}

/**
 * 세션 기록을 통째로 읽는다. 구독을 등록해 replay(스냅샷 + 기록 + 로그)를 받은 뒤 바로 푼다.
 * 토큰 탭이 이 기록에서 실행별 보고서를 만든다(token-report). 없는 세션은 subscribe가 404로 알린다.
 */
export function sessionHistory(id: string): StudioEvent[] {
  const events: StudioEvent[] = [];
  const unsubscribe = subscribe(id, (event) => events.push(event));
  unsubscribe();
  return events;
}

/**
 * 화면용 거울: 수명 코어의 점유를 `snapshot.running`·`exporting`에 옮긴다(ADR-207). 판정은 거울이 아니라 코어(`session.life.claims`)에 묻는다.
 * 바쁘지 않으면 취소 중 표시도 지운다
 */
function mirrorBusy(session: Session): void {
  const { claims } = session.life;
  session.snapshot.running = claims.busy;
  session.exporting = claims.exporting;
  if (!claims.busy) session.snapshot.cancelling = undefined;
}

/** 보조 작업의 점유를 그 표로 푼다 */
function releaseTicket(session: Session, ticket: number): void {
  session.life.claims.release(ticket);
  mirrorBusy(session);
}

/** 에이전트가 끝나 체크포인트를 저장하는 단계로 넘어간다: 더는 취소를 받지 않는다(`session.run`을 떼고 점유의 단계를 바꾼다) */
function detachRun(session: Session, run: ActiveRun): void {
  if (session.run === run) session.run = undefined;
  session.life.claims.setPhase(run.ticket, 'saving');
}

/** 저장 중이던 터미널 실행을 다시 연다(게이트가 도는 사이 HEAD가 움직였거나 커밋 전에 내용이 바뀐 경우). 점유가 그대로 이 실행의 것일 때만 */
function reattachRun(session: Session, run: ActiveRun): boolean {
  if (!session.life.claims.setPhase(run.ticket, 'running')) return false;
  session.run = run;
  return true;
}

/** 취소 중으로 표시한다(토큰 한도). 점유의 단계도 바꾼다 */
function markRunCancelling(session: Session, run: ActiveRun): void {
  session.life.claims.setPhase(run.ticket, 'cancelling');
}

/**
 * 처리 중인 요청을 취소한다. 샌드박스는 그대로 두고, 에이전트를 멈춘 뒤 이번 요청의 변경을 마지막 체크포인트로 되돌린다.
 * 되돌리기는 실행 쪽에서 이어서 하므로 바로 돌아가고 결과는 run_finished로 알린다
 */
export function cancelRun(id: string, runId: string): void {
  const session = requireSession(id);
  // 판정은 코어가 한다: 실행 없음·다른 runId·저장 중은 409, 이미 취소 중이면 조용히 돌아온다. 통과하면 단계가 `취소 중`이 된다
  if (session.life.claims.cancelRun(runId) === 'already') return;
  const run = session.run;
  if (!run || run.id !== runId) return;
  run.stopReason = 'user';
  session.snapshot.cancelling = 'user';
  emit(session, { type: 'run_cancelling', runId });
  run.cancel.abort(new DOMException('요청을 취소했습니다', 'AbortError'));
  // 터미널에서 시작한 실행이면 CLI에도 멈추라고 알린다(Esc). 실행을 닫는 일은 중단 신호를 듣는 쪽이 한다
  if (run.terminal) interruptSessionTerminal(id);
}

export async function stopSession(id: string): Promise<SessionSnapshot> {
  const session = requireSession(id);
  // 멈추기를 시작한다. 이 순간부터 지금 켜는 중인 샌드박스의 결과는 늦은 결과라 상태를 바꾸지 않는다(트러블슈팅 213)
  const begin = session.life.beginStop();
  if (begin === 'stopped') return session.snapshot;
  // 다른 호출이 멈추는 중이면 그 끝을 기다린다(같은 단계를 두 번 밟지 않는다)
  if (begin === 'joined') {
    await session.life.joinStop();
    return session.snapshot;
  }
  // 실행이 열려 있는 채 멈추면 그 실행이 바꾼 파일은 되돌려지지 않고 남는다(멈추는 중에는 되돌리지 않는다). 내 폴더 세션을 이어서 작업할 때 그 파일을 직접 수정으로 커밋하지 않게
  // 모든 파일을 검증 안 된 에이전트 변경으로 기억한다(ADR-218). 중지 신호를 올리기 전에 정한다 — 실행이 늦게 쓰는 파일까지 덮는다
  if (session.snapshot.workspace === 'local' && (session.run !== undefined || session.terminalSaving !== undefined)) {
    session.keptAgentChanges = mergeKept(session.keptAgentChanges ?? [], [KEPT_UNKNOWN]);
  }
  // 중지 신호는 멈추기를 시작한 호출이 바로 올린다(호출이 돌아오기 전에 올라가 있어야 한다). 이 뒤의 단계와 그 순서·실패 처리는 Rust 수명 코어가 정한다(STOP_STEPS)
  session.stop.abort();
  // 병합 미리 재생(ADR-267): 이 세션의 표시를 지우고 다른 세션에서도 이 세션 항목을 뺀다. 도는 재생의 늦은 결과는 `alive()`가 버린다
  session.snapshot.mergePreview = undefined;
  forgetMergePreviewPeer(id);
  // 켜 둔 확인 선언 변경 허용은 멈추면 지운다(N2, ADR-215). 허용은 사람이 "다음 요청 하나"에 켠 것이다. 멈춘 세션을 나중에 이어서 작업할 때 그 사이의 첫 요청이 가져가면 사람이 모르는 요청의 선언 변경이 받아들여진다
  session.snapshot.allowCheckChangesNext = undefined;
  await session.life.runStop({
    // 감시가 담아 둔 위반은 세션이 멈추면 지운다
    clear_violation: () => {
      session.pendingViolation = undefined;
    },
    // 멈춘 세션에는 사람을 기다리는 터미널도 없다(B7)
    clear_terminal_attention: () => {
      clearTerminalAttention(session);
      clearTerminalInferred(session);
    },
    // 터미널에서 연 실행은 기다리는 러너가 없다. 여기서 닫아 두지 않으면 세션에 걸린 채 남는다(끝났다는 알림은 내지 않는다 — 멈춘 세션의 실행은 기록을 읽을 때 중단으로 본다)
    settle_terminal_run: async () => {
      const terminalRun = openTerminalRun(session);
      if (terminalRun) await settleTerminalRun(session, terminalRun, { status: 'cancelled', summary: '세션을 멈췄습니다.' });
    },
    abort_log_follower: () => session.logFollower?.abort(),
    clear_usage_timer: () => clearInterval(session.usageTimer),
    // 터미널 실행의 정체 감시도 멈춘다(#B5). 세션에 타이머가 걸린 채 남지 않게 한다
    stop_stall_watch: () => stopTerminalStallWatch(session),
    close_file_watcher: () => session.fileWatcher?.close(),
    // 세션 터미널의 컨테이너는 compose 밖에서 띄운 것이라 따로 지운다(#673)
    dispose_terminal: () => disposeSessionTerminal(id, session.sandbox.id),
    // 터미널이 부르던 관문도 닫는다. 그 뒤에 늦게 온 훅은 닿지 못하고, CLI는 막히지 않은 채 끝난다
    close_gateway: () => {
      // 멈춘 세션에는 활동 기록(코드 조각·명령 결과)을 남기지 않는다(#1411). 관문이 닫힌 뒤라 늦은 훅이 다시 채우지 못한다
      try {
        return closeSessionGateway(id);
      } finally {
        if (session.terminalActivity) clearActivityLog(session.terminalActivity);
      }
    },
    destroy_sandbox: () => session.sandbox.destroy(),
    // 로컬 미리보기 프록시(ADR-113)도 가리키던 서비스가 없어지므로 함께 닫는다
    close_preview_proxies: () => closeServicePreviewProxies(id),
    mark_services_stopped: () => {
      // 옛 코드는 여기서 `snapshot.running = false`로 남의 점유까지 지웠다. 이제 점유는 수명 코어가 들고, 멈추기가 상태를 `stopped`로 바꿀 때(아래 `apply_status`) 코어가 비운다(ADR-207)
      // 사라진 주소로 미리보기를 계속 띄우지 않게 한다
      for (const service of session.snapshot.services) {
        Object.assign(service, { state: 'stopped', url: undefined, previewUrl: undefined, detail: undefined });
        emit(session, { type: 'service', service: service.name, state: 'stopped' });
      }
    },
    // 코어가 이 단계 앞에서 상태를 stopped로 바꿨다. 거울(snapshot)에 옮기고 알린다
    apply_status: () => {
      applyStatus(session, session.life.current());
      // 코어가 상태를 바꾸며 실행·보조 작업의 점유를 비웠다. 거울에 옮긴다(옛 `mark_services_stopped`의 `running=false`가 하던 일)
      mirrorBusy(session);
    },
    // 중지한 세션에는 재는 것이 없다. 연결 상태를 남기면 다음에 올릴 때 낡은 값이 보인다.
    // 상태를 바꾼 뒤에 지운다 — 먼저 지우면 정리하는 몇 초 동안 화면이 "준비됨"으로 돌아간다
    clear_sandbox_link: () => {
      if (session.snapshot.sandboxLink) {
        delete session.snapshot.sandboxLink;
        emit(session, { type: 'sandbox_link' });
      }
    },
    flush_persist: () => flushPersist(session),
  });
  return session.snapshot;
}

/**
 * 작업 목록에서 세션 기록 자체를 지운다(중지와 다르다 — 중지는 샌드박스만 내리고 기록은 남긴다).
 * 실행 중(샌드박스가 떠 있거나 준비 중)이면 지우지 않고 먼저 멈추라고 알린다. 세션 하나만 지우는 화면 동작은
 * 사용자가 실행 중인 세션을 실수로 잃지 않도록 명시적으로 멈춘 뒤에만 허용한다(플릿·작업 계획을 통째로 지울 때는
 * stopAndDeleteSession으로 먼저 멈추고 지운다 — 그 경우는 상위 묶음을 지우겠다는 의사가 이미 분명하다).
 * 지운 뒤에는 작업 복사본(또는 내 폴더 세션의 상태 폴더)도 디스크에서 지운다. 내 폴더 세션은 사용자의 폴더 자체를
 * 지우면 안 되므로 항상 상태 폴더(stateDir)만 지운다.
 */
export async function deleteSession(id: string): Promise<void> {
  await recoverSessions();
  const live = store.sessions.get(id);
  const entry = archived.get(id);
  if (!live && !entry) throw new StudioError(404, '세션을 찾을 수 없습니다');
  // 켜지 못한(failed) 세션은 목록에 멈출 버튼이 없다. 남은 컨테이너를 먼저 정리(중지)하고 지운다
  if (live?.snapshot.status === 'failed') await stopSession(id).catch(() => {});
  const snapshot = (live ?? entry)!.snapshot;
  // 판정은 Rust `delete_check`가 한다: idle(지연 기동, 아직 켜지 않음)은 지울 샌드박스가 없어 그대로 지울 수 있고 그 밖의 실행 중 상태는 먼저 멈춰야 한다(409).
  // 지울 폴더는 저장 파일의 경로 글자가 아니라 이 세션을 만들거나 읽어 온 폴더(home)다. 저장 파일의 경로가 home과 다르면(링크·`..`·다른 세션 폴더·저장소 밖) 거절한다
  const home = (live ?? entry)!.home;
  const root = sessionsRoot();
  assertDeletable(root, home, snapshot);
  // 실행·보조 작업·터미널 실행·올리기가 점유 중이면 상태가 idle(지연 기동)이어도 지우지 않는다. 지우면 돌고 있는 CLI가 지운 폴더에서 계속 돌고, 끝나며 저장을 예약해 지운 폴더를 되살린다.
  // 먼저 멈추면(stopAndDeleteSession) 점유가 비워져 지울 수 있다. 위 상태 판정과 아래 맵에서 빼기 사이에 기다림이 없다
  live?.life.claims.checkDelete();

  if (live) {
    live.persist.cancel();
    store.sessions.delete(id);
    registry.unregister(id);
    forgetMergePreviewPeer(id);
    notifyAgentsChanged();
  }
  if (entry) archived.delete(id);

  // 복사 모드 세션이면 claude의 폴더 신뢰 기록도 지운다(ADR-222). 폴더가 있을 때 지워야 실제 경로로 맞출 수 있어 폴더보다 먼저 한다
  await forgetFolderTrust(snapshot, home);
  // 닫는 중인 터미널의 쓰다 만 글 저장이 끝난 뒤에 지운다(늦게 끝난 쓰기가 지운 폴더를 되살리거나 지우기와 겹치지 않게, ADR-237)
  await settleDraftStops();
  // 화면 꼬리 파일(가린 화면 글)도 먼저 지운다. 폴더를 통째로 지우는 것이 거절돼도 남지 않게. 일반 파일일 때만 지운다
  await settleScrollbackStops();
  await removeScrollbackFile(terminalScrollbackFile(stateDirOf(snapshot)));
  // 내 폴더 세션이어도 사용자 폴더는 지우지 않는다: 세션 폴더(상태 폴더)만 지운다. Rust가 지우기 직전에 다시 확인한다
  await removeSessionHome(root, home, snapshot);
}

/**
 * 세션을 멈추고 b-studio 기록까지 지운다(최선 노력, 실패해도 던지지 않는다).
 * 플릿·작업 계획을 통째로 지울 때 구성원 세션을 함께 정리하는 데 쓴다 — 상위 묶음을 지우겠다는 의사가
 * 이미 분명하므로, 화면에서 낱개 세션을 지울 때와 달리 실행 중이어도 먼저 멈추고 지운다.
 */
export async function stopAndDeleteSession(id: string): Promise<void> {
  await stopSession(id).catch(() => {});
  await deleteSession(id).catch(() => {});
}

/**
 * 중지된 세션을 같은 작업 복사본과 체크포인트로 새 샌드박스에서 다시 띄운다.
 * 이 프로세스에서 중지한 세션과 이전 스튜디오 프로세스가 남긴 세션 모두 같은 id로 이어진다
 */
export async function resumeSession(id: string): Promise<SessionSnapshot> {
  await recoverSessions();
  const live = store.sessions.get(id);
  const entry = archived.get(id);
  // 판정은 Rust 레지스트리가 한다: 없음 404, 멈추지 않음 409, 이미 이어받는 중 409. 통과하면 이어받는 중에 넣는다(아래 finally에서 뺀다)
  registry.beginResume(id, entry !== undefined);

  let release: (() => void) | undefined;
  try {
    let data: PersistedBody;
    let history: StudioEvent[];
    if (live) {
      // 중지한 세션의 늦은 저장이 새 세션의 파일을 덮어쓰지 않게 기다린다
      live.persist.cancel();
      await live.persist.idle();
      data = persistedBody(live);
      history = closeUnfinished(live.record.trimmedHistory(), INTERRUPTED_BY_STOP);
    } else {
      await entry!.cleanup;
      data = entry!.data;
      history = entry!.record.history();
    }

    // 이어서 작업하는 세션도 지금 스튜디오 서버에 설정한 한도를 따른다
    const tokenLimit = sessionTokenLimit();
    // 실행 경로는 이 세션이 저장한 backend를 따른다. 다만 **지금 서버가 허용하는 백엔드**여야 한다.
    // 예전의 "만들 때 모드와 같아야 한다" 검사가 막던 것(예: 개인 PC에서 claude-code로 만든 세션을 API 모드 공유 서버에서
    // 이어서 돌리면 서버에서 로컬 CLI를 부르게 된다)을 허용 목록으로 계속 막는다
    assertResumableBackend(data.snapshot);
    // 저장 파일이 가리키는 폴더(workDir·stateDir)가 이 세션을 만들거나 읽어 온 폴더가 아니면 그 폴더를 건드리지 않는다(되돌리기·체크포인트가 그 폴더에서 돈다)
    const home = live ? live.home : entry!.home;
    assertResumableHome(home, data.snapshot);
    const { workDir } = data.snapshot;
    const local = data.snapshot.workspace === 'local';
    if (local) assertLocalFolderAllowed();
    if (!(await stat(workDir).then((info) => info.isDirectory(), () => false))) {
      throw new StudioError(409, `${local ? '내 폴더가' : '작업 복사본이'} 없어 이어서 작업할 수 없습니다: ${workDir}`);
    }
    if (local) release = claimFolder(workDir, id);

    // 내 폴더 방식: 만들 때 남긴 실제 경로를 읽어 쓴다(지금 다시 재면 꺼진 사이 바뀐 링크 너머를 믿는다, #1885)
    const pinnedReal = local ? await readPinnedFolder(stateDirOf(data.snapshot), workDir) : null;
    const checkpoints = new CheckpointStore(workDir, {
      author: gitAuthor(),
      ...(local ? { gitDir: path.join(stateDirOf(data.snapshot), '.git'), pinWorkTree: { real: pinnedReal } } : { excludedFiles: generatedFilePaths }),
    });
    const projectRoot = await checkpoints.projectRoot();
    // 이른 거절: 아무것도 바꾸기 전에 작업 복사본의 프로젝트·시크릿을 읽어 상태 코드를 정한다. 복사 모드는 이 값으로 샌드박스·세션을 만들지 않는다:
    // 아래에서 남은 변경(게이트를 거치지 않았다)을 버리므로 여기서 읽은 값에는 버릴 변경의 설정이 들어 있을 수 있다(#1856). 버린 뒤 다시 읽는다
    // studio.yaml 형식이 틀리면(도그푸딩 마찰 131) 사람이 직접 고쳐야 이어서 작업할 수 있다. 어느 필드가 틀렸는지는
    // SpecError.message에 이미 있으니, 고칠 수 있는 길(작업 복사본의 파일 경로, 되면 마지막 체크포인트 스냅샷 경로)만 덧붙인다
    // 작업 복사본 studio.yaml의 지문은 선언을 읽기 전에 잡는다. 이어받기의 찾기가 커밋 직전에 다시 본다(#1907, ADR-358)
    const specStamp = await secretSpecStamp(projectRoot);
    const earlyProject = await loadProject(projectRoot).catch(async (error: unknown) => {
      if (!(error instanceof SpecError)) throw error;
      throw new StudioError(400, `${error.message}\n\n${await describeSpecRecoveryHint(checkpoints, projectRoot)}`);
    });
    const earlySecrets = await resolveSecrets(earlyProject);
    // 만들 때 쓰는 값. 내 폴더 방식은 폴더의 변경을 체크포인트로 남길 뿐 파일을 바꾸지 않아 이 값을 그대로 쓴다. 복사 모드는 버린 뒤 다시 읽은 값으로 바꾼다
    let project = earlyProject;
    let secrets = earlySecrets;
    // 체크포인트를 남기기 전의 마지막 체크포인트. DB 복원 기준점이자, 게이트 없는 체크포인트가 지킬 시크릿 선언을 읽는 자리다(#1859)
    const previous = (await checkpoints.list())[0]!;
    let discarded: string[] = [];
    let discardBackup: DiscardBackup | undefined;
    let restoredRecords: string[] = [];
    let localEdits: Checkpoint | undefined;
    /** 이어서 작업하는 내 폴더 세션이 여전히 검증 안 된 에이전트 변경으로 기억하는 파일 */
    let resumedKept: string[] = [];
    let resumeDocsCheckpoint: Checkpoint | undefined;
    // 게이트 없이 남기는 체크포인트(직접 수정·문서 지키기)의 시크릿 찾기는 작업 복사본의 선언 ∪ 마지막 체크포인트의 선언으로 한다(#1859).
    // 작업 복사본에서만 선언을 지워도 체크포인트가 선언한 시크릿의 값을 찾는다. 체크포인트의 선언을 확인하지 못하면 찾기가 던진다(남길 파일이 있을 때만 막는다)
    const finder = await resumeSecretFinder(checkpoints, previous.sha, earlyProject, earlySecrets, specStamp);
    if (!finder.known) console.error(`[b-studio] 세션 ${id}의 마지막 체크포인트 시크릿 선언을 확인하지 못했습니다:`, finder.reason);
    if (local) {
      // 샌드박스를 멈춘 동안 IDE에서 고친 파일일 수 있어 버리지 않고 체크포인트로 남긴다
      // 멈추기 전에 에이전트가 바꿔 검증 없이 남은 파일은 직접 수정이 아니라 변경으로 남긴다(ADR-218, N12). 저장 파일의 기억은 옛 파일이면 없고 모양이 틀리면 모든 파일로 읽는다
      const committed = await commitLocalEdits(checkpoints, finder.find, undefined, restoreKept(data.keptAgentChanges) ?? []).catch((error: unknown) => {
        throw new StudioError(409, `폴더에서 바뀐 파일을 체크포인트로 남기지 못해 이어서 작업하지 않았습니다: ${describe(error)}`);
      });
      localEdits = committed.checkpoint;
      resumedKept = committed.kept;
      if (localEdits) history = [...history, { type: 'local_edits_saved', checkpoint: localEdits, reason: 'resume' }];
    } else {
      // 끝내지 못한 요청이 남긴 변경은 검증 게이트를 통과하지 않았으므로 버리지만, 문서는 먼저 지키고(ADR-099)
      // 남은 변경은 되살릴 수 있게 백업한 뒤에야 마지막 체크포인트에서 시작한다
      // 체크포인트의 시크릿 선언을 확인하지 못했는데 지킬 문서가 있으면 아무것도 바꾸기 전에 거절한다(#1859). 찾기 자신도 던지므로 그 사이 생긴 문서도 검사 없이 남지 않는다
      if (!finder.known && (await checkpoints.pendingFiles()).some(isDocPath)) {
        throw new StudioError(409, `${CHECKPOINT_SECRETS_UNKNOWN}. 바뀐 문서가 있어 이어서 작업하지 않았습니다(아무것도 바꾸지 않았습니다)`);
      }
      const { docsCheckpoint: docs, files, backup, restoredRecords: restored } = await discardWorkingCopy(checkpoints, projectRoot, finder.find);
      discarded = files;
      discardBackup = backup;
      restoredRecords = restored;
      resumeDocsCheckpoint = docs;
      if (docs) history = [...history, { type: 'docs_checkpoint', checkpoint: docs }];
      // 서비스 선택·새 샌드박스·세션은 버린 뒤의 작업 복사본(마지막 체크포인트)에서 **다시** 읽고 같은 확인(형식·시크릿)을 다시 돈 값으로만 만든다(#1856, Rust는 ADR-347).
      // 여기서 걸리면 세션은 멈춘 채이고 버린 변경은 보관본에 있으며 새 샌드박스는 만들지 않는다
      ({ project, secrets } = await reloadProjectAfterDiscard(id, projectRoot));
    }
    const list = await checkpoints.list();
    const head = list[0]!;
    const restoredLedger = restoreAgentLedger(data.agentLedger);
    const restoredConversation = restoreTerminalConversation(data.terminalConversation);
    const restoredAutoTier = restoreAutoTier(data.terminalAutoTier);
    // 이어서 작업해도 프로젝트에서 저장한 서비스 선택(ADR-083)을 다시 따른다(세션이 멈춰 있는 동안 화면에서 바꿨을 수 있다)
    const { selected: serviceSelection, addedServices } = await resolveServiceSelection(project, data.snapshot.projectId);
    const provider = providerFromEnv();
    // 이어서 작업할 때도 샌드박스의 평가 자산 자리 종류·첫 내용은 마지막 체크포인트의 판으로 정한다(#745). 꺼내지 못하면 세션을 만들지 않는다
    let initialAssets: EvaluationAssetContent[] = [];
    try {
      initialAssets = await evaluationAssetContents(checkpoints, project.spec.workflow?.evaluationAssets ?? [], head.sha);
    } catch (error) {
      throw new StudioError(500, `평가 자산을 준비하지 못해 세션을 만들지 않았습니다: ${describe(error)}`);
    }
    const sandbox = await provider.create(project, { secrets, ...(initialAssets.length > 0 ? { evaluationAssets: initialAssets } : {}) });

    const session = newSession({
      home,
      snapshot: {
        ...data.snapshot,
        ...projectViews(project, 'starting', project.offServices),
        status: 'starting',
        error: undefined,
        running: false,
        cancelling: undefined,
        // 이어받은 세션은 허용 없이 시작한다. 멈춘 사이 켜졌거나 옛 파일(읽어 온 기록)에 실려 있어도 지운다(N2, ADR-215)
        allowCheckChangesNext: undefined,
        // 병합 미리 재생은 살아 있는 세션끼리 본 결과라 이어받으면 비운다(ADR-267)
        mergePreview: undefined,
        tokenLimit,
        usage: undefined,
        runtime: provider.isolation,
        checkpoints: list,
        repository: await describeRepository(checkpoints, data.sourceDirtyFiles),
      },
      project,
      sandbox,
      heldSecretNames: Object.keys(secrets),
      provider: provider.name,
      checkpoints,
      history,
      // 열려 있는 화면의 구독을 그대로 넘겨받는다
      listeners: live?.listeners ?? entry!.listeners,
      demoIndex: data.demoIndex,
      sourceDirtyFiles: data.sourceDirtyFiles,
      // 에이전트 내역(#849). 모양이 틀리거나 이 필드가 생기기 전 기록이면 없다
      ...(restoredLedger ? { agentLedger: restoredLedger } : {}),
      // 이어 붙일 CLI 대화(#872). 모양이 틀리거나 이 필드가 생기기 전 기록이면 없다
      ...(restoredConversation ? { terminalConversation: restoredConversation } : {}),
      ...(restoredAutoTier ? { terminalAutoTier: restoredAutoTier } : {}),
      // 이어서 작업하기는 샌드박스를 바로 켠다(지연 기동이 아니다)
      lazy: false,
      serviceSelection,
      // 이어서 작업해도 열어 둔 미리보기 주소가 그대로 동작하게 같은 토큰을 쓴다
      previewToken: data.previewToken ?? randomBytes(16).toString('hex'),
    });
    // 기억한 Git 상태를 되살린다(이슈 #699). 이 기록이 없던 옛 세션이거나, 이어서 시작하며 b-studio가 HEAD를
    // 움직였으면(문서·직접 수정 체크포인트) 지금 값을 그 시점의 것으로 믿고 채운다
    session.git = data.git && !localEdits && !resumeDocsCheckpoint ? data.git : await initialGitMemory(checkpoints);
    if (resumedKept.length > 0) session.keptAgentChanges = resumedKept;
    // 멈추기 전에 되돌리고 알리지 못한 것
    const restoreNotice = parseRestoreNotice(data.restoreNotice);
    if (restoreNotice) session.restoreNotice = restoreNotice;
    // 게이트를 거쳐 만든 체크포인트 목록을 이어 간다. 모양이 틀리면 아무것도 믿지 않는다
    if (Array.isArray(data.gatedCheckpoints)) session.gatedCheckpoints = data.gatedCheckpoints.filter((sha): sha is string => typeof sha === 'string');

    // 사람도 바로 보도록 같은 사실을 알림 이벤트로도 남긴다(도그푸딩 마찰 138, ADR-146)
    if (addedServices.length > 0) {
      emit(session, { type: 'notice', text: `compose에 새로 생긴 부가 서비스를 켰습니다(끄려면 서비스 메뉴에서): ${addedServices.join(', ')}`, at: new Date().toISOString() });
    }
    if (restoredRecords.length > 0) emit(session, { type: 'notice', text: verificationRestoredNotice(restoredRecords), at: new Date().toISOString() });

    archived.delete(id);
    store.sessions.set(id, session);
    registerSession(session);
    registerCleanup();
    const preview = previewConfig();
    if (preview) ensurePreviewGateway(preview);
    for (const listener of session.listeners) replay(session, listener);
    void flushPersist(session);
    // 이어서 작업하기는 만들자마자 켠다. bootPromise를 남겨 지연 기동 경로(ensureBooted)와 같은 규칙을 쓴다
    // DB 복원 기준점은 항상 previous.sha(이 함수 맨 위, localEdits·discardWorkingCopy가 새 체크포인트를 남기기 전에
    // 잡아 둔 값)를 쓴다. localEdits·discardWorkingCopy가 만드는 체크포인트는 saveDatabases를 부르지 않아 DB 덤프가
    // 없으므로, boot()가 그 체크포인트의 sha로 복원하면 덤프를 찾지 못해 DB가 그대로 남는다(ADR-018·ADR-131 실측)
    session.bootPromise = startBoot(session, { discarded, discardBackup, databaseFrom: previous.sha });
    return session.snapshot;
  } finally {
    registry.endResume(id);
    release?.();
  }
}

/**
 * 다시 켜기에서 남은 변경을 버린 뒤의 작업 복사본으로 프로젝트와 시크릿을 다시 읽는다(#1856). 버리기 전의 읽기와 같은 확인(형식·시크릿)을 다시 돈다.
 * 걸리면 409로 거절한다: 세션은 멈춘 채이고 버린 변경은 보관본에 있다. 까닭(파일 경로가 들 수 있다)은 서버 로그에만 남기고 응답 글에는 서버 경로를 싣지 않는다
 */
async function reloadProjectAfterDiscard(id: string, projectRoot: string): Promise<{ project: LoadedProject; secrets: Record<string, string> }> {
  try {
    const project = await loadProject(projectRoot);
    return { project, secrets: await resolveSecrets(project) };
  } catch (error) {
    console.error(`[b-studio] 세션 ${id}는 남은 변경을 버린 뒤의 프로젝트가 확인에 걸려 이어서 작업하지 않았습니다:`, describe(error));
    throw new StudioError(
      409,
      '남은 변경을 버린 뒤의 마지막 체크포인트 프로젝트(studio.yaml·compose·시크릿)가 확인에 걸려 이어서 작업하지 않았습니다. 세션은 멈춘 채이고 버린 변경은 보관본에 있습니다(까닭은 서버 로그에 있습니다)',
    );
  }
}

/**
 * 프로세스마다 한 번, 세션 폴더에 남은 세션을 읽는다.
 * 비정상 종료로 샌드박스가 남은 세션은 샌드박스를 정리하고, 모든 세션을 중지 상태로 보여 준다
 */
export function recoverSessions(): Promise<void> {
  store.recovery ??= recover().catch((error: unknown) => console.error('[b-studio] 이전 세션을 읽지 못했습니다', error));
  return store.recovery;
}

async function recover(): Promise<void> {
  for (const stored of await readStoredSessions(sessionsRoot())) {
    // 한 세션이 예상 밖으로 던져도 그 세션만 건너뛴다. 복구는 프로세스마다 한 번이라, 여기서 멈추면 뒤 세션이 서버를 다시 띄울 때까지 없다.
    // 삼키지 않는다: 세션 폴더와 까닭을 로그에 남기고, 파일은 그대로 둔다
    try {
      recoverOne(stored);
    } catch (error) {
      console.error(`[b-studio] 세션 폴더 ${stored.home}를 복구하지 못해 건너뜁니다`, describe(error));
    }
  }
}

function recoverOne(stored: StoredSession): void {
  const { data } = stored;
  // 저장 모양이 복구·목록이 읽는 자리와 맞지 않으면 그 세션만 건너뛴다. 기본값으로 채워 올리지 않고, 틀린 파일의 id로 샌드박스·터미널을 치우지도 않는다
  const shapeError = storedShapeError(data);
  if (shapeError) {
    console.error(`[b-studio] 세션 폴더 ${stored.home}의 저장 모양이 맞지 않아 복구하지 않았습니다: ${shapeError}`);
    return;
  }
  const { id } = data.snapshot;
  if (store.sessions.has(id) || archived.has(id)) return;
  // 판정(Rust)은 `planRecovery`가 한다. 같은 세션 폴더를 쓰는 다른 스튜디오 프로세스가 실행 중이면 그 세션은 건드리지 않는다
  const plan = planRecovery(data.snapshot.status, data.owner.pid, data.sandbox.id, data.savedAt);
  if (plan.skip) {
    // 조용히 건너뛰면 목록에서 세션이 사라져도 흔적이 없다(#1921). 두 엔진이 같은 글을 남긴다
    console.warn(`[b-studio] 세션 ${id}의 주인 프로세스(pid ${data.owner.pid})가 살아 있어 다른 스튜디오가 쓰는 세션으로 보고 복구하지 않았습니다`);
    return;
  }

  // idle은 샌드박스를 한 번도 켜지 않은 세션이라 정리할 컨테이너가 없다. 끼어든 요청도 없다
  const { interrupted } = plan;
  // 저장한 기록을 세션 기록(Rust)에 올리지 못하거나(없거나 배열이 아니거나 JSON 문법 밖이거나 너무 깊다) 끝나지 못한 요청을 닫지 못하면
  // (예: null 이벤트) 그 세션만 건너뛴다. 파일은 그대로 두고, 다른 세션의 복구는 이어간다
  const { record } = stored;
  try {
    if (stored.historyError) throw new Error(stored.historyError);
    record.closeUnfinished(interrupted ? INTERRUPTED_BY_RESTART : INTERRUPTED_BY_STOP);
  } catch (error) {
    console.error(`[b-studio] 세션 ${id}의 저장한 기록을 읽지 못해 복구하지 않았습니다`, describe(error));
    return;
  }
  const entry: ArchivedSession = {
    home: stored.home,
    data,
    snapshot: archivedSnapshot(data, interrupted ? '스튜디오 서버가 다시 시작돼 이전 샌드박스를 정리하는 중입니다.' : undefined),
    record,
    listeners: new Set(),
    cleanup: Promise.resolve(),
  };
  archived.set(id, entry);
  if (interrupted) entry.cleanup = cleanupSandbox(entry);
  // 세션 터미널의 컨테이너는 샌드박스(compose 프로젝트) 밖에 있어 위의 정리로 지워지지 않는다. 샌드박스를 켜지 않은(idle) 세션에도
  // 있을 수 있다 — 터미널은 샌드박스 없이 열린다. 멈춘 세션은 멈출 때 이미 지웠다
  if (plan.cleanupTerminal) entry.cleanup = entry.cleanup.then(() => cleanupTerminalLeftovers(id, data.sandbox.id, plan.sandboxIdOk));
}

/**
 * 이전 스튜디오 프로세스가 남긴 세션 터미널을 치운다: 에이전트 컨테이너와, 그 컨테이너에 붙였던 관문 설정(토큰이 든 폴더).
 * 남겨 두면 스튜디오를 다시 띄울 때마다 세션마다 컨테이너가 하나씩 쌓인다(작업 복사본을 붙든 채로). 실패해도 세션을 여는 데는 지장이 없다
 */
async function cleanupTerminalLeftovers(sessionId: string, sandboxId: string, sandboxIdOk: boolean): Promise<void> {
  // 저장된 기록의 값으로 컨테이너를 지운다. b-studio가 만든 id의 꼴이 아니면 지우지 않는다(샌드박스 정리와 같은 규칙).
  // 꼴을 보지 않으면 손상된 기록이 이름이 "-agent"로 끝나는 남의 컨테이너를 가리킬 수 있다
  if (!sandboxIdOk) {
    console.error('[b-studio] 이전 세션 터미널을 정리하지 않았습니다: 샌드박스 id의 꼴이 아닙니다', sessionId);
    return;
  }
  await disposeSessionTerminal(sessionId, sandboxId).catch((error: unknown) => console.error('[b-studio] 이전 세션 터미널을 정리하지 못했습니다', sessionId, describe(error)));
  // 스튜디오를 다른 방식으로 띄웠을 수 있다. 두 방식이 남긴 찌꺼기(컨테이너, 토큰이 든 관문 설정)를 모두 치운다
  await removeTerminalLeftovers(sandboxId);
}

async function cleanupSandbox(entry: ArchivedSession): Promise<void> {
  const { id: sandboxId, provider: providerName } = entry.data.sandbox;
  let error: string;
  let cleaned = false;
  try {
    const provider = providerFromEnv();
    if (provider.name !== providerName || !provider.cleanup) {
      throw new Error(`지금 설정한 샌드박스 제공자(${provider.name})가 이 세션을 만든 제공자(${providerName})와 다릅니다`);
    }
    await provider.cleanup(sandboxId);
    cleaned = true;
    error = '스튜디오 서버가 다시 시작돼 이전 샌드박스를 정리했습니다. 작업 복사본과 체크포인트는 남아 있어 이어서 작업할 수 있습니다.';
  } catch (cause) {
    error = `이전 샌드박스 ${sandboxId}를 정리하지 못했습니다: ${describe(cause)}`;
  }

  entry.snapshot = { ...entry.snapshot, error };
  for (const listener of entry.listeners) listener({ type: 'status', status: 'stopped', error });
  // 정리하지 못했으면 파일을 그대로 두어 다음 실행에서 다시 정리한다
  if (cleaned) {
    entry.data = { ...entry.data, savedAt: new Date().toISOString(), owner: { pid: process.pid }, snapshot: entry.snapshot };
    await writeStoredSession(entry.data, entry.record, entry.home).catch((cause: unknown) => console.error('[b-studio] 세션 상태를 저장하지 못했습니다', cause));
  }
}

/** 헤더의 "+N" 팝오버·서비스 메뉴가 보여 줄 서비스 목록 한 줄 */
export interface ServiceSelectionView {
  name: string;
  role: 'managed' | 'supporting';
  selected: boolean;
  /** 이 서비스가 기대는(compose depends_on) 서비스 이름 */
  dependsOn: string[];
  /** 지금 선택 중 이 서비스에 기대는 서비스 이름. 끄기 전 경고에 쓴다(비어 있으면 안전하게 끌 수 있다) */
  dependents: string[];
}

/** 이 세션이 띄울 수 있는 서비스와 지금 선택 상태(ADR-083) */
export function listServiceSelection(id: string): ServiceSelectionView[] {
  const session = requireSession(id);
  const { project, serviceSelection } = session;
  const managedNames = new Set(project.managed.map(([name]) => name));
  return [...project.composeServices]
    .sort((a, b) => Number(managedNames.has(b)) - Number(managedNames.has(a)) || a.localeCompare(b))
    .map((name) => ({
      name,
      role: managedNames.has(name) ? 'managed' : 'supporting',
      selected: serviceSelection.has(name),
      dependsOn: project.dependsOn[name] ?? [],
      dependents: dependentsOf(name, serviceSelection, project.dependsOn),
    }));
}

/**
 * 서비스 하나를 켜거나 끈다(ADR-083). 껐는데 다른 선택된 서비스가 기대고 있어도 막지 않고 경고 문구만 돌려준다.
 * 선택은 프로젝트 상태 폴더에 저장해 다음 세션·기동에도 이어진다. 세션이 떠 있으면 컨테이너도 바로 켜거나 끈다
 * (관리형 서비스를 켤 때는 restart()로 다시 빌드하고 준비될 때까지 기다린다. 끌 때·부가 서비스는 setServiceRunning을 쓴다)
 */
export async function setSessionServiceSelection(id: string, service: string, on: boolean): Promise<{ selection: ServiceSelectionView[]; warning?: string }> {
  const session = requireSession(id);
  const { project } = session;
  if (!project.composeServices.includes(service)) throw new StudioError(404, `'${service}'은(는) 이 프로젝트의 서비스가 아닙니다`);
  const isManaged = project.managed.some(([name]) => name === service);
  const dependents = !on ? dependentsOf(service, session.serviceSelection, project.dependsOn) : [];
  const warning = dependents.length > 0 ? `${dependents.join(', ')}가 ${service}에 기댑니다 — 끄면 ${dependents.join(', ')}가 여기에 붙지 못할 수 있습니다` : undefined;

  const next = new Set(session.serviceSelection);
  if (on) next.add(service);
  else next.delete(service);
  session.serviceSelection = next;
  project.offServices = computeOffServices(project, next);
  // known도 지금 compose 서비스 전체로 같이 저장해 둔다(도그푸딩 마찰 138, ADR-146) — 사람이 지금 끈 서비스를
  // 다음에 "새로 생긴 서비스"로 잘못 보지 않게 한다
  await writeServiceSelection(session.snapshot.projectId, [...next], serviceSelectionStateDir(), project.composeServices);

  // 세션이 아직 켜지지 않았으면(idle) 다음 기동 때 선택이 반영되므로 지금 컨테이너를 건드리지 않는다
  if (session.snapshot.status === 'ready' || session.snapshot.status === 'starting') {
    if (isManaged && on) {
      // restart()가 빌드하고 준비 판정까지 기다리며, 화면 상태(starting → probing → ready/failed)도 직접 알린다
      await session.sandbox.restart(service, { signal: session.stop.signal, onStatus: (event) => onServiceStatus(session, event) });
    } else if (!session.sandbox.setServiceRunning) {
      throw new StudioError(501, '이 샌드박스 제공자는 서비스를 켜고 끄는 것을 지원하지 않습니다');
    } else {
      await session.sandbox.setServiceRunning(service, on, { signal: session.stop.signal });
      // 관리형 서비스를 껐을 때만 화면 상태가 있다(부가 서비스는 ServiceView가 없다)
      if (isManaged) onServiceStatus(session, { service, phase: 'off' });
    }
  }

  return { selection: listServiceSelection(id), ...(warning ? { warning } : {}) };
}

/** 화면 확인 스크린샷을 세션 폴더에 저장한다. 저장 위치는 agent가 모른다 */
function saveSessionArtifact(session: Session, runId: string, input: { name: string; data: Buffer; contentType: 'image/png' | 'image/jpeg' }): Promise<string> {
  return saveArtifact(stateDirOf(session.snapshot), runId, input);
}

/** 라우트가 산출물을 내려줄 때 쓴다. 중지된 세션의 산출물도 볼 수 있게 스냅샷으로 세션 폴더를 찾는다 */
export async function readSessionArtifact(id: string, segments: readonly string[]): Promise<{ file: string; contentType: 'image/png' | 'image/jpeg' }> {
  const snapshot = getSnapshot(id);
  if (!snapshot) throw new StudioError(404, '세션을 찾을 수 없습니다');
  return resolveArtifact(stateDirOf(snapshot), segments);
}

/** 탐색형 QA 행동마다 찍은 썸네일을 산출물로 저장하고 식별자를 돌려준다 */
export async function saveExploreQaArtifact(id: string, input: { name: string; data: Buffer; contentType: 'image/png' | 'image/jpeg' }): Promise<string> {
  const session = requireSession(id);
  return saveArtifact(stateDirOf(session.snapshot), 'explore-qa', input);
}

/** 세션 상태 폴더(작업 복사본의 루트). 탐색형 QA가 끝난 실행을 파일로 남길 자리를 정하는 데 쓴다 */
export function sessionStateDir(id: string): string {
  return stateDirOf(requireSession(id).snapshot);
}

/**
 * 화면 미리보기 iframe이 열 로컬 프록시 주소(ADR-113). 원격 미리보기 게이트웨이(previewUrl)를 켰으면 그 주소가
 * 이미 studio와 다른 출처로 위치 알림을 스크립트로 심어 보내므로, 이 로컬 프록시는 게이트웨이를 안 쓸 때만 부른다.
 * 서비스가 재시작해 포트가 바뀌어도 프록시는 유지하고 가리키는 주소만 바꾼다
 */
export async function localPreviewUrl(id: string, service: string): Promise<string> {
  const session = requireSession(id);
  if (session.snapshot.status !== 'ready') throw new StudioError(409, '샌드박스가 준비된 뒤에 미리보기를 열 수 있습니다');
  const view = session.snapshot.services.find((candidate) => candidate.name === service);
  if (!view?.url) throw new StudioError(409, `${service} 서비스의 주소가 없습니다. 서비스가 준비된 뒤 다시 시도하세요`);
  return ensureServicePreviewProxy(id, service, view.url);
}

/**
 * 탐색 QA 브라우저가 열 미리보기 주소. iframe 미리보기와 같은 규칙(게이트웨이 주소가 있으면 그것, 없으면 서비스 주소)을 쓴다.
 * 서버가 직접 여는 주소이므로 다른 출처로 나가지 않도록 이 값만 넘긴다
 */
export function exploreQaPreviewUrl(id: string, service: string): string {
  const session = requireSession(id);
  if (session.snapshot.status !== 'ready') throw new StudioError(409, '샌드박스가 준비된 뒤에 탐색 QA 브라우저를 열 수 있습니다');
  const view = session.snapshot.services.find((candidate) => candidate.name === service);
  if (!view) throw new StudioError(404, `${service} 서비스가 없습니다`);
  const url = view.previewUrl ?? view.url;
  if (!url) throw new StudioError(409, `${service} 서비스의 미리보기 주소가 없습니다. 서비스가 준비된 뒤 다시 시도하세요`);
  return url;
}

/**
 * 탐색 QA 브라우저가 요청해도 되는 출처 목록. 세션의 모든 서비스 주소(루프백·미리보기 게이트웨이)의 출처를 모은다.
 * 프론트가 다른 포트의 백엔드를 부르므로 한 서비스만 허용하면 앱이 망가지고, 그 밖의 출처로는 나가지 못하게 한다
 */
export function exploreQaAllowedOrigins(id: string): string[] {
  const session = requireSession(id);
  const origins = new Set<string>();
  for (const service of session.snapshot.services) {
    for (const url of [service.url, service.previewUrl]) {
      if (!url) continue;
      try {
        origins.add(new URL(url).origin);
      } catch {
        // 준비 중 잠깐 이상한 값이 있어도 다른 서비스 주소는 살린다
      }
    }
  }
  return [...origins];
}

/**
 * 탐색형 QA가 세션의 백엔드·모델 선택을 그대로 물려받기 위한 정보. api 백엔드는 세션이 고른 모델로 바로 쓸 ModelClient를
 * 만들어 주고, claude-code 백엔드는 작업 디렉터리와 넘길 모델 이름만 돌려준다(실행은 explore-qa-runs.ts가 한다).
 * 그 밖의 백엔드(codex·commandcode·opencode·gemini)는 아직 지원하지 않는다 — 각 CLI의 b-studio 도구 연결 방식이
 * 서로 달라(스트리밍 입력·MCP 구성이 제각각) 탐색형 QA까지 넓히는 일은 이후 과제로 남긴다.
 */
export type ExploreQaBackend =
  | { kind: 'api'; client: ModelClient }
  | { kind: 'claude-code'; cwd: string; model?: string }
  | { kind: 'unsupported'; backend: SessionMode };

export function exploreQaBackendFor(id: string): { projectRoot: string; backend: ExploreQaBackend } {
  const session = requireSession(id);
  const backend = sessionBackend(session.snapshot);
  const projectRoot = session.project.root;
  if (backend === 'api') {
    let model;
    try {
      model = modelById(session.snapshot.modelId ?? 'anthropic-default');
    } catch {
      model = modelById('anthropic-default');
    }
    return { projectRoot, backend: { kind: 'api', client: clientForModel(model, session.snapshot.effort) } };
  }
  if (backend === 'claude-code') {
    const chosen = cliModelOverride(session.snapshot.modelId);
    // "자동"은 CLI에 넘기지 않는다(#1842): 앞서 터미널을 띄울 때 고른 단계, 없으면 보통 만들기의 기본 단계
    const model = isAutoModel(chosen) ? chooseTerminalAutoModel({ ...(session.terminalAutoTier ? { stickyTier: session.terminalAutoTier } : {}), nowMs: Date.now() }).tier : chosen;
    return { projectRoot, backend: { kind: 'claude-code', cwd: projectRoot, ...(model ? { model } : {}) } };
  }
  return { projectRoot, backend: { kind: 'unsupported', backend } };
}

/** 대화 입력창의 모델 선택 화면용. 이 세션 백엔드에서 고를 수 있는 목록과 지금 고른 값(모델·노력 단계)을 함께 돌려준다 */
export async function sessionModelPicker(id: string): Promise<ModelPickerView> {
  const session = requireSession(id);
  return listSelectableModels(sessionBackend(session.snapshot), session.snapshot.modelId, session.snapshot.effort);
}

/**
 * 대화 입력창에서 이 세션이 쓸 모델·노력 단계를 바꾼다. 다음 요청부터 적용된다
 * (planRun이 매번 session.snapshot.modelId·effort를 다시 읽는다).
 * 요청을 처리하는 동안에는 바꾸지 못한다(실행 중인 요청과 엇갈리지 않게).
 *
 * modelId·effort 둘 다 **넘기지 않으면(undefined) 지금 값을 그대로 둔다** — 팝오버가 둘 중 하나만 바꿀 수 있다(PATCH와 같은 규칙).
 * 값을 넘기면(빈 문자열 포함) 그 필드를 그 값으로 바꾼다. 빈 문자열은 "기본"(오버라이드 없음)으로 되돌리는 명시적 요청이다.
 * 바뀐 값은 이 프로젝트·백엔드의 다음 새 세션 기본값으로도 남긴다(model-defaults.ts)
 */
export async function setSessionModel(id: string, modelId: string | undefined, effort?: string): Promise<ModelPickerView> {
  const session = requireSession(id);
  session.life.claims.rejectBusy('set_model');
  const backend = sessionBackend(session.snapshot);
  if (modelId !== undefined) {
    const trimmedModel = modelId.trim();
    const modelCheck = await isSelectableModel(backend, trimmedModel);
    if (!modelCheck.ok) throw new StudioError(400, modelCheck.reason ?? `이 백엔드에서 고를 수 없는 모델입니다: ${trimmedModel}`);
    session.snapshot.modelId = trimmedModel || undefined;
    rememberProjectModelDefault(session.snapshot.projectId, backend, session.snapshot.modelId);
  }
  if (effort !== undefined) {
    const trimmedEffort = effort.trim();
    // modelId도 이번 호출에서 함께 바뀌었으면 그 새 모델을 기준으로 노력 단계를 확인한다(api 백엔드는 모델마다 지원이 다르다)
    const effortCheck = await isSelectableEffort(backend, session.snapshot.modelId, trimmedEffort);
    if (!effortCheck.ok) throw new StudioError(400, effortCheck.reason ?? `이 백엔드에서 고를 수 없는 노력 단계입니다: ${trimmedEffort}`);
    session.snapshot.effort = (trimmedEffort || undefined) as Effort | undefined;
    rememberProjectEffortDefault(session.snapshot.projectId, backend, session.snapshot.effort);
  }
  emit(session, { type: 'model', modelId: session.snapshot.modelId, effort: session.snapshot.effort });
  return listSelectableModels(backend, session.snapshot.modelId, session.snapshot.effort);
}

export async function setSessionLabel(id: string, label: string): Promise<SessionSnapshot> {
  const session = requireSession(id);
  const problem = sessionLabelProblem(label);
  if (problem) throw new StudioError(400, problem);
  const clean = cleanSessionLabel(label);
  if (clean) session.snapshot.label = clean;
  else delete session.snapshot.label;
  session.updatedAt = new Date().toISOString();
  schedulePersist(session);
  // 보고 있는 화면(세션 화면 머리, 나란히 보기 칸)이 바로 바뀌게 알린다. 새로 붙는 화면은 스냅샷에서 받으므로 기록에 쌓지 않는다
  emit(session, clean ? { type: 'label', label: clean } : { type: 'label' });
  return session.snapshot;
}

/**
 * 샌드박스를 켠다. 동시에 여러 번 불려도 한 번만 켜도록 bootPromise를 공유한다.
 * 이미 켜져 있으면 그냥 돌아오고, 중지 상태면 이유와 함께 거부한다.
 * 실패(failed) 상태는 여기서 끝내지 않는다 — Docker 데몬이 잠깐 죽어 있다가 돌아온 경우(콜리마 재시작 등)
 * 실패를 캐시해 버리면 데몬이 살아난 뒤에도 영원히 같은 옛 오류만 돌려주게 된다. 실패 뒤 다음 시도는
 * 항상 새 bootPromise로 compose build/up을 실제로 다시 밟아 지금 데몬 상태를 묻는다(스튜디오 서버 재시작 없이도)
 * 지연 기동 세션의 첫 필요(샌드박스 도구·첫 파일 변경·게이트·"지금 켜기")가 모두 이 한 곳을 지난다
 */
async function ensureBooted(session: Session): Promise<void> {
  // 켜야 하는가는 Rust 수명 코어가 정한다(켜져 있음·중지됨·켜는 중·켜기 시작). 멈추는 중인 세션은 새로 켜지 않는다
  const request = session.life.requestBoot();
  if (request.action === 'ready') return;
  if (request.action === 'stopped') throw new StudioError(409, '중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다');
  if (request.action === 'start') {
    // 처음 켤 때는 의존성 설치 때문에 몇 분 걸릴 수 있다. 켜는 동안 도구 호출·게이트는 이 promise를 기다린다
    emit(session, { type: 'notice', text: '샌드박스를 켜는 중입니다 (처음이면 1분 안팎)', at: new Date().toISOString() });
    if (request.change) applyStatus(session, request.change);
    session.bootPromise = boot(session, request.generation);
  }
  await session.bootPromise;
  // 켜기가 실패하면 상태가 failed로 바뀐다. 기다리는 사이에 멈추기가 시작됐으면(상태는 아직 stopped가 아닐 수 있다) 켜지 못한 것이 아니라 멈춘 세션이다
  if (session.life.stopping || session.life.status === 'stopped') throw new StudioError(409, '중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다');
  if (session.life.status !== 'ready') {
    const reason = session.snapshot.error ?? '알 수 없는 이유';
    const failure = new StudioError(502, `샌드박스를 켜지 못했습니다: ${reason}`);
    // 이 오류가 켜기 실패에서 난 것임을 오류에 적어 둔다(ADR-217, N7). 턴 끝의 예외 경로는 세션에 남은 표시가 아니라 이 기록으로 플랫폼 실패를 알아본다.
    // 켜기가 실패한 상태일 때만 적는다: 켜는 중이거나 늦은 결과로 상태가 바뀌지 않았다면 남은 표시는 앞선 켜기의 것일 수 있다
    if (session.life.status === 'failed') bootFailureErrors.set(failure, { platform: session.bootPlatformFailure === true, reason });
    throw failure;
  }
}

/** `ensureBooted`가 던진 켜기 실패 오류 → 그 켜기 실패가 샌드박스·도커 쪽이었는가와 사유. 오류 객체로만 알아본다(세션에 남은 표시는 근거가 아니다, ADR-217) */
const bootFailureErrors = new WeakMap<object, { platform: boolean; reason: string }>();

/**
 * 세션을 만들자마자(또는 이어받자마자) 켠다. 처음 상태가 `starting`이라 상태를 바꾸지 않고 켜기만 시작한다(옛 `startBoot`는 `starting`이면 다시 알리지 않았다).
 * `ensureBooted`와 같은 코어 규칙(켜기 세대)을 쓴다
 */
function startBoot(session: Session, resumed?: BootResume): Promise<void> {
  const request = session.life.requestBoot();
  if (request.action !== 'start') return Promise.resolve();
  if (request.change) applyStatus(session, request.change);
  return boot(session, request.generation, resumed);
}

/** "지금 켜기": 샌드박스를 지금 켠다. 진행은 이벤트로 알린다(boot API가 쓴다) */
export async function bootSession(id: string): Promise<SessionSnapshot> {
  const session = requireSession(id);
  await ensureBooted(session);
  return session.snapshot;
}

/**
 * resumed가 있으면 이어서 작업하는 세션이다. 새 샌드박스의 데이터베이스를 마지막 체크포인트 상태로 맞춘다.
 * databaseFrom은 이어서 작업하기 전에 폴더의 수정을 새 체크포인트로 남겼을 때, 데이터베이스 상태를 가져올 그 앞 체크포인트다
 */
interface BootResume {
  discarded: string[];
  discardBackup?: DiscardBackup;
  databaseFrom?: string;
}

/**
 * `generation`은 이 켜기의 세대다(`life.requestBoot`가 돌려준 값). 끝났다고 알릴 때(`bootFinished`) 함께 알리고, 그 사이에 멈추기가 시작됐거나 다른 켜기가 시작됐으면
 * 코어가 늦은 결과로 보고 상태를 바꾸지 않는다(트러블슈팅 213: 옛 코드는 멈추는 중에 끝난 켜기도 ready를 내고 감시를 다시 켰다)
 */
async function boot(session: Session, generation: number, resumed?: BootResume): Promise<void> {
  const signal = session.stop.signal;
  session.bootingSince = new Date().toISOString();
  const onStatus = (event: ServiceStatusEvent) => onServiceStatus(session, event);
  try {
    await session.sandbox.start({
      signal,
      onStatus,
      // 이 세션이 고른 서비스만 띄운다(ADR-083). 목록에 없는 managed 서비스는 onStatus가 'off'로 알린다
      services: [...session.serviceSelection],
      // 스냅샷 사용 여부는 로그 탭에서 서비스 로그와 함께 보여 준다
      onSnapshot: (event) =>
        emit(session, { type: 'log', service: event.service, text: `[jangseung] ${describeSnapshotEvent(event)}`, at: new Date().toISOString() }),
      // 트러블슈팅 #90: 알려진 일시 오류(ETXTBSY 등)로 죽어 한 번 다시 띄운 사실도 로그 탭에 남긴다 —
      // 성공·실패와 무관하게 재시도했다는 사실 자체를 조용히 넘기지 않는다
      onTransientRetry: (event) =>
        emit(session, {
          type: 'log',
          service: event.service,
          text: `[jangseung] ${event.service} 서비스가 일시 오류로 죽어 한 번 더 띄웁니다: ${event.reason}`,
          at: new Date().toISOString(),
        }),
      // 서비스가 준비된 직후 읽은 기동 중 수신/송신 바이트를 세션 기록에 남긴다(작업 분해 지표도 이 스냅샷에서 읽는다)
      onBootNetwork: (network) => {
        session.snapshot.bootNetwork = network;
        emit(session, { type: 'boot_network', at: new Date().toISOString(), network });
      },
    });
    // 샌드박스가 켜지는 사이에 멈추기가 시작됐으면(또는 서버가 끝나는 중이면) 이 켜기의 나머지는 하지 않는다. 결과를 알려도 코어가 무시한다
    if (signal.aborted || !session.life.live(generation)) return;
    // 샌드박스가 준비되면 평가 자산의 복사본도 마지막 체크포인트의 판으로 맞춘다(#745). 실패하면 세션을 ready로 두지 않는다
    await syncEvaluationAssetsFromCheckpoint(session);
    const head = session.snapshot.checkpoints[0]!;
    if (!resumed) {
      // 서비스가 마이그레이션까지 마친 상태를 세션 시작 체크포인트의 데이터베이스 상태로 남긴다
      await saveDatabases(session, head.sha);
    } else {
      const from = resumed.databaseFrom ?? head.sha;
      const database = await session.databases.restore(from, signal);
      // 기동 전에 서버가 멈춰 저장한 상태가 없거나 폴더의 수정을 새 체크포인트로 남겼으면, 지금 상태를 그 체크포인트의 상태로 남긴다
      if (from !== head.sha || database.states.some((state) => state.action === 'missing')) await saveDatabases(session, head.sha);
      let restarted: ServiceCheck[] = [];
      if (database.dependents.length > 0) {
        // 복원한 데이터베이스에 붙어 있던 연결과 캐시를 버리도록 의존 서비스를 다시 띄운다
        restarted = (await restartServicesFor(session.sandbox, session.project, [], { signal, onStatus }, { alsoRestart: database.dependents })).restarted;
      }
      emit(session, { type: 'resumed', checkpoint: head, discarded: resumed.discarded, databases: database.states, restarted, backup: resumed.discardBackup });
    }
    finishBoot(session, generation, { ok: true });
  } catch (error) {
    if (signal.aborted || !session.life.live(generation)) return;
    // 실패를 알리기 전에 컨테이너의 마지막 줄을 실행 탭 로그에 남긴다. 화면이 실패를 보고 그 로그를 가리키기 때문이다
    await captureFailureLogs(session);
    session.bootPlatformFailure = error instanceof SandboxError && error.platform;
    finishBoot(session, generation, { ok: false, error: describe(error) });
  }
}

/** 켜기가 끝났다고 코어에 알리고, 상태가 바뀌었을 때만(늦은 결과가 아닐 때만) 거울에 옮긴다. `ready`면 감시를 켠다 */
function finishBoot(session: Session, generation: number, outcome: { ok: true } | { ok: false; error: string }): void {
  const change = session.life.bootFinished(generation, outcome);
  if (change) applyStatus(session, change);
}

/**
 * 에이전트의 자가 확인 범위(JANGSEUNG_SELF_CHECK=lean|full, 기본 lean — ADR-064).
 * lean은 게이트가 하는 전체 빌드·테스트와 끝난 변경의 재시작·HTTP 확인을 되풀이하지 말라고 안내하고, 성공한 명령 출력을 짧게 돌려준다.
 * E7에서 성공은 9/9로 같고 성공 1건당 토큰은 41% 적었다. full은 이전 동작이다
 */
export function selfCheckMode(env: Record<string, string | undefined> = process.env): SelfCheckMode {
  const raw = readEnv(env, 'JANGSEUNG_SELF_CHECK')?.trim();
  if (!raw || raw === 'lean') return 'lean';
  if (raw === 'full') return 'full';
  throw new StudioError(500, `JANGSEUNG_SELF_CHECK는 full 또는 lean이어야 합니다 (지금 값: ${raw})`);
}

/**
 * 세션·사람 토큰 한도에 이미 닿았으면 새 요청을 거절하는 글(요청 시작의 409와 터미널 시작 전 확인이 같은 글이다). 넘지 않았으면 undefined.
 * 사람별 사용량 파일을 읽을 수 없으면 던진다(한도가 조용히 꺼지지 않게)
 */
function startLimitMessage(session: Session, by: string | undefined): string | undefined {
  const limit = session.snapshot.tokenLimit;
  const verdict = judgeLimits({ sessionTokens: totalTokens(session.snapshot.tokens), ...(limit !== undefined ? { sessionLimit: limit } : {}), ...(by ? { by } : {}) });
  if (verdict === 'session') return `이 세션은 토큰 한도(${formatTokenCount(limit ?? 0)})에 도달해 새 요청을 받지 않습니다. 새 세션을 시작해 이어서 작업하세요`;
  if (verdict === 'user') {
    const personal = userLimitSetting(by);
    return `${describeWindow(personal?.window ?? 'day')} 쓸 수 있는 토큰 한도(${formatTokenCount(personal?.limit ?? 0)})에 도달해 새 요청을 받지 않습니다. 기간이 바뀐 뒤에 다시 요청하세요`;
  }
  return undefined;
}

/**
 * 한도에 다가가는 단계(50%·80%)를 처음 넘을 때 한 번씩 알린다(#1427). **알리기만 한다** — 한도를 넘었는지는 `judgeRunLimits`가 따로 판정하고 이 함수는 그 결과를 읽지도 바꾸지도 않는다.
 * 여기서 던져도 한도 확인이 건너뛰어지지 않도록 모든 오류를 삼켜 로그로 남긴다(알림이 없는 쪽이 막는 쪽이 없는 것보다 낫다). 사용량을 읽지 못한 한도는 0%로 읽지 않고 알리지 않는다.
 * extra는 아직 세션 합계에 들어오지 않은 잠정 추가분(대화 실행), ledger는 사람 몫을 셀 이 실행의 원장이다
 */
function noteLimitStages(session: Session, by: string | undefined, ledger: RunLedger | undefined, extra = 0): void {
  try {
    const memory = (session.limitStages ??= {});
    const limit = session.snapshot.tokenLimit;
    if (limit !== undefined) {
      const step = advanceStage(memory.session, `session:${limit}`, totalTokens(session.snapshot.tokens) + extra, limit);
      memory.session = step.memory;
      if (step.alert) emit(session, { type: 'notice', text: `이 세션이 토큰 한도의 ${step.alert}%에 다다랐습니다(한도 ${formatTokenCount(limit)}). 한도를 넘으면 쓰기를 막고 실행을 멈춥니다`, at: new Date().toISOString() });
    }
    const setting = userLimitSetting(by);
    if (setting && by) {
      let used: number | undefined;
      try {
        used = userUsedTokens(userTokens(by, setting.window), ledger ? { accum: ledger.accum + extra, saved: ledger.saved } : extra > 0 ? { accum: extra, saved: 0 } : undefined);
      } catch {
        // 사용량 파일을 읽지 못했다: 모름이다(알리지 않는다). 막는 쪽은 judgeRunLimits가 따로 멈춘다
        used = undefined;
      }
      const step = advanceStage(memory.user, `user:${by}:${setting.window}:${setting.limit}`, used, setting.limit);
      memory.user = step.memory;
      if (step.alert) emit(session, { type: 'notice', text: `${describeWindow(setting.window)} 쓸 수 있는 개인 토큰 한도의 ${step.alert}%에 다다랐습니다(한도 ${formatTokenCount(setting.limit)}). 한도를 넘으면 쓰기를 막고 실행을 멈춥니다`, at: new Date().toISOString() });
    }
  } catch (error) {
    console.error('[b-studio] 토큰 한도 단계 알림을 내지 못했습니다', describe(error));
  }
}

/**
 * 터미널 사용량을 사람 몫에 더한다(#B5 수정 2차). 실행에 붙든 안 붙든 받은 만큼(usage)을 세션 주인 몫으로 더한다
 * (터미널 실행의 by도 주인이다). chargeUser와 같은 조건(사람 한도를 정했을 때만)으로 기록한다.
 * 열린 실행이 있고 그 실행의 사람이 주인이면 그 실행의 원장에 센다(ADR-209)
 */
function chargeTerminalOwnerUsage(session: Session, usage: AgentUsage): void {
  const by = session.snapshot.owner;
  const setting = userLimitSetting(by);
  if (!by || !setting) return;
  // 앞서 쓰지 못한 몫이 있으면 먼저 다시 쓴다(ADR-213, U1)
  flushOwnerUnsaved(session);
  const open = openTerminalRun(session);
  const ledger = open && open.by === by ? (open.userLedger ??= newLedger()) : undefined;
  if (chargeUserUsage(by, usage, setting.window, ledger)) return;
  // 쓰지 못했다. 한도 판정은 그 원장의 누적이 센다(ADR-209). 파일에는 없으므로 기억해 두었다가 다음에 다시 쓴다 — 이 요청을 다시 받지 않아도 사람 몫에서 빠지지 않게
  const unsaved = (session.ownerUnsaved ??= new Map());
  unsaved.set(ledger, addTokens(unsaved.get(ledger), usage));
}

/** 앞서 쓰지 못한 터미널 사용량을 사람 몫에 다시 쓴다. 쓰지 못하면 그대로 둔다(다음에 다시). 사람 한도를 정하지 않았으면 쓸 곳이 없으니 기억을 비운다 */
function flushOwnerUnsaved(session: Session): void {
  const unsaved = session.ownerUnsaved;
  if (!unsaved || unsaved.size === 0) return;
  const by = session.snapshot.owner;
  const setting = userLimitSetting(by);
  if (!by || !setting) {
    unsaved.clear();
    return;
  }
  for (const [ledger, usage] of [...unsaved]) if (retryUserUsage(by, usage, setting.window, ledger)) unsaved.delete(ledger);
}

/** 한도로 멈췄을 때 어느 한도인지 알린다. 사람 한도는 새 세션을 만들어도 풀리지 않으므로 구분해서 말한다 */
function limitReason(run: Pick<ActiveRun, 'limitKind' | 'by'>, limit: number | undefined): string {
  if (run.limitKind === 'usage_unreadable') return '사람별 토큰 사용량 기록을 읽지 못해';
  if (run.limitKind === 'user') {
    const personal = userLimitSetting(run.by);
    return `${describeWindow(personal?.window ?? 'day')} 쓸 수 있는 토큰 한도(${formatTokenCount(personal?.limit ?? 0)})에 도달해`;
  }
  return `세션 토큰 한도(${formatTokenCount(limit ?? 0)})에 도달해`;
}

/** 멈춘 이유와 되돌린 결과. revertError가 있으면 되돌리지 못했다 */
export function stoppedSummary(run: Pick<ActiveRun, 'stopReason' | 'limitKind' | 'by'>, limit: number | undefined, reverted: string[] | undefined, revertError: unknown, keptDocs: readonly string[] = []): string {
  if (run.stopReason === 'budget') {
    const reason = `${limitReason(run, limit)} 요청을 멈췄습니다`;
    if (!reverted) return `${reason}. 변경을 되돌리지 못했습니다: ${describe(revertError)}`;
    return `${reason}. ${revertedText(reverted, keptDocs)}`;
  }
  if (!reverted) return `요청을 취소했지만 변경을 되돌리지 못했습니다: ${describe(revertError)}`;
  return reverted.length > 0 ? `요청을 취소하고 ${revertedText(reverted, keptDocs)}` : `요청을 취소했습니다. ${revertedText(reverted, keptDocs)}`;
}

/**
 * 세션 상태는 ready인데 studio 밖에서(사람·다른 과정이) edge·부가 서비스 컨테이너를 지운 경우를 겨냥한다
 * (도그푸딩 마찰 130, 트러블슈팅 86). 상태 필드만 보고 그대로 요청을 보내면 첫 샌드박스 도구부터
 * "service ... is not running"으로 실패하고, 에이전트는 원인을 몰라 restart_service·service_stats 같은
 * 도구를 턴 상한까지 반복한다. 모델을 부르기 전에 한 번 확인해, 없으면 이 세션의 compose 프로젝트 안에서만
 * 다시 올린다(ADR-143). 복구에 실패하면 모델을 아예 부르지 않고 바로 알려 턴을 한 개도 쓰지 않는다 —
 * ensureInfra가 없는 제공자(지연 기동으로 아직 한 번도 안 띄운 세션 포함)는 건너뛴다
 */
async function ensureReadySessionInfra(session: Session, signal: AbortSignal): Promise<{ ok: true } | { ok: false; reason: string }> {
  if (session.snapshot.status !== 'ready' || !session.sandbox.ensureInfra) return { ok: true };
  let result: Awaited<ReturnType<NonNullable<Sandbox['ensureInfra']>>>;
  try {
    result = await session.sandbox.ensureInfra([...session.serviceSelection], { signal });
  } catch (error) {
    return { ok: false, reason: `샌드박스 인프라 문제라 코드로 고칠 수 없습니다 — 컨테이너 상태를 확인하지 못했습니다: ${describe(error)}` };
  }
  if (result.recovered.length > 0) {
    emit(session, {
      type: 'notice',
      text: `세션 상태는 준비됨이었지만 컨테이너가 없어 이 세션 범위에서 다시 올렸습니다: ${result.recovered.join(', ')}`,
      at: new Date().toISOString(),
    });
  }
  if (!result.ok) {
    return {
      ok: false,
      reason: `샌드박스 인프라 문제라 코드로 고칠 수 없습니다 — ${(result.missing ?? []).join(', ') || '일부 컨테이너'}를 다시 올리지 못했습니다: ${result.reason ?? '알 수 없는 이유'}`,
    };
  }
  return { ok: true };
}

/**
 * 마지막 체크포인트(ref)에 커밋된 평가 자산을 꺼낸다(#745). 커밋된 판을 읽으므로 실행 전에 백그라운드나 사람이 작업 복사본에서
 * 바꿔 둔 내용은 들어가지 않는다. 링크·서브모듈은 넣지 않는다(일반 파일 100644·100755만). 자산의 종류도 이 판이 정한다 —
 * 작업 복사본의 지금 모습(파일·링크·없음)을 보지 않는다. 폴더 자산은 커밋된 일반 파일만 꺼내고 링크는 빈 폴더가 된다
 */
async function evaluationAssetContents(checkpoints: CheckpointStore, declared: readonly string[], ref: string): Promise<EvaluationAssetContent[]> {
  const assets: EvaluationAssetContent[] = [];
  for (const assetPath of declared) {
    const blob = await checkpoints.blobAt(assetPath, ref);
    if (blob.kind === 'file') {
      assets.push({ path: assetPath, kind: 'file', files: [{ path: assetPath, content: blob.content, executable: blob.executable }] });
      continue;
    }
    const files = await checkpoints.listBlobs(ref, assetPath);
    assets.push({ path: assetPath, kind: 'directory', files: files.map((file) => ({ path: file.path, content: file.content, executable: file.executable })) });
  }
  return assets;
}

/**
 * 평가 자산의 복사본을 마지막 체크포인트에 커밋된 판으로 맞춘다(#745). 컨테이너에는 작업 복사본의 자산이 아니라 이 복사본이
 * 읽기 전용으로 붙는다. 선언이 없거나 제공자가 복사본을 지원하지 않으면 아무 일도 하지 않는다.
 * 읽기·쓰기에 실패하면 던진다 — 빈 복사본으로 테스트가 도는 것을 조용히 넘기지 않는다
 */
async function syncEvaluationAssetsFromCheckpoint(session: Session): Promise<void> {
  const declared = session.project.spec.workflow?.evaluationAssets ?? [];
  const sandbox = session.sandbox;
  if (declared.length === 0 || !sandbox.syncEvaluationAssets) return;
  const ref = session.snapshot.checkpoints[0]?.sha;
  if (!ref) throw new StudioError(502, '평가 자산을 꺼낼 마지막 체크포인트가 없습니다');
  await sandbox.syncEvaluationAssets(await evaluationAssetContents(session.checkpoints, declared, ref));
}

/**
 * 세션을 만들거나 이어서 작업할 때 기억할 Git 상태(작업 복사본 밖, 세션 저장)를 지금 값으로 채운다(이슈 #699).
 * 이 기록이 없던 옛 세션은 처음 읽을 때의 값을 그 시점의 것으로 믿는다. 분리된 HEAD 등 브랜치가 없는 모양이면 없다
 */
async function initialGitMemory(checkpoints: CheckpointStore): Promise<RememberedGit | undefined> {
  const read = await checkpoints.headState().then((state) => state, () => undefined);
  if (!read?.head || !read.branch) return undefined;
  // 원격 주소를 읽지 못한 것과 원격이 없는 것은 다르다. 읽지 못했는데 "없음"으로 기억하면 나중의 원격 주소 확인이 열린다(ADR-218). 코어가 모르는 것이 있으면 기억하지 않는다고 정한다
  const origin = await checkpoints.remoteUrl().then(
    (url) => (url ? { kind: 'url' as const, url } : { kind: 'none' as const }),
    () => ({ kind: 'failed' as const }),
  );
  return decideInitialMemory(read, origin);
}

/**
 * b-studio가 스스로 HEAD를 움직이는 자리마다 기억해 두는 Git 상태를 지금 HEAD로 맞춘다(이슈 #699).
 * 세션 브랜치와 마지막 체크포인트를 지금 값으로 새로 적고, 기억한 원격 주소는 그대로 둔다. 분리된 HEAD 등
 * b-studio가 움직인 것이 아닌 모양이면 건드리지 않는다(그 모양은 다음 턴의 검사가 잡는다)
 */
async function rememberGit(session: Session, created?: string): Promise<void> {
  // 이 함수는 체크포인트를 남기거나 복원·따라잡기·되돌리기로 작업 복사본의 기준(HEAD)이 바뀐 직후에 불린다. desk 목록이 5초 기억한 "바뀐 파일 수"는
  // 옛 기준으로 센 값이라 틀리므로 버리고, 새 기준으로 다시 읽은 값이 들어온 뒤에 이어 간다(이슈 #1711). 읽지 못해도 풀린다
  await pendingFilesCache.refresh(session.snapshot.id);
  const read = await session.checkpoints.headState().then((state) => state, () => undefined);
  // b-studio가 방금 만든 커밋(복원 대상 포함)을 알면 지금 HEAD를 다시 읽은 값이 아니라 그 커밋을 기억한다(이슈 #706, ADR-218). 만든 직후에 끼어든
  // 커밋이 있으면 기억과 HEAD가 달라 다음 검사가 잡는다. 읽지 못했거나 분리된 HEAD면 기억하지 않는다(코어)
  const memory = decideRemember(read, created);
  if (!memory) return;
  session.git = { branch: memory.branch, lastCheckpoint: memory.lastCheckpoint, ...(session.git?.originUrl ? { originUrl: session.git.originUrl } : {}) };
}

/**
 * 작업 복사본의 Git을 에이전트가 고칠 수 있는 방식인가(이 컴퓨터 방식, 이슈 #706). 컨테이너 방식은 `.git`을 읽기 전용으로
 * 붙여 HEAD가 b-studio 밖에서 움직이지 않는다. 방식 값을 읽지 못하면 의심하는 쪽으로 둔다
 */
function untrustedGit(): boolean {
  try {
    return sessionTerminalMode() === 'host';
  } catch {
    return true;
  }
}

/**
 * 그 시점의 시크릿 선언(만들 때 ∪ 작업 복사본 ∪ 마지막 체크포인트)을 다시 읽는다(#1862·#1879). 체크포인트의 찾기, 게이트의 누출 검사, 출력 가림이 모두 이것을 쓴다.
 * 세션이 쥐지 않은 이름 중 값을 구한 것은 샌드박스의 가림에 더한다(넓히기만 한다): 그 뒤의 출력(로그·명령 출력·도구 결과·활동 기록·코드 탭 diff·되돌림 패치)에서 가린다.
 * 확인하지 못하면 까닭(서버 경로가 들 수 있다)은 서버 로그에만 남기고, 세션에는 가리지 못할 수 있다는 알림을 (상태가 바뀔 때) 한 번 낸다. 던지지 않는다
 */
async function refreshSessionSecrets(session: Session): Promise<SessionSecretFinder> {
  // 지문은 읽기 전에 잡는다: 읽는 동안 바뀌었으면 다음 확인에서 다시 읽는다
  const stamp = await secretSpecStamp(session.project.root);
  const finder: SessionSecretFinder = await sessionSecretFinder(session.checkpoints, session.snapshot.checkpoints[0]?.sha, session.project, {
    names: session.heldSecretNames ?? [],
    find: (text) => session.sandbox.findSecrets(text),
  });
  session.secretSpecStamp = stamp;
  finder.specStamp = stamp;
  let addFailure: string | undefined;
  if (Object.keys(finder.added).length > 0) {
    try {
      session.sandbox.addSecrets?.(finder.added);
    } catch (error) {
      // 가림에 더하지 못했다: 찾기(게이트·체크포인트)는 그대로 막지만 출력은 가리지 못할 수 있다고 알린다
      addFailure = `구한 시크릿 값을 출력 가림에 더하지 못했습니다: ${describe(error)}`;
    }
  }
  if (finder.known && addFailure === undefined) {
    session.secretsUnredactedNoticed = undefined;
  } else {
    console.error(`[b-studio] 세션 ${session.snapshot.id}의 시크릿 선언을 확인하지 못했습니다:`, finder.reason ?? addFailure);
    if (!session.secretsUnredactedNoticed) {
      session.secretsUnredactedNoticed = true;
      emit(session, { type: 'notice', text: SECRETS_UNREDACTED_NOTICE, at: new Date().toISOString() });
    }
  }
  return finder;
}

/**
 * 작업 복사본 studio.yaml이 마지막으로 다시 읽은 뒤 바뀌었으면 시크릿 선언을 다시 읽는다(#1879). 훅(도구 쓰기 직전·도구 끝·턴 끝)·파일 감시·화면 요청이 부른다.
 * 바뀌지 않았으면 파일 상태 두 번만 본다(체크포인트의 선언은 체크포인트·게이트 때 다시 읽는다)
 */
async function refreshSessionSecretsIfSpecChanged(session: Session): Promise<void> {
  if ((await secretSpecStamp(session.project.root)) === session.secretSpecStamp) return;
  await refreshSessionSecrets(session);
}

/**
 * 세션 중에 남기는 체크포인트(게이트 체크포인트·문서 체크포인트·되돌리기의 문서 지키기·내 폴더 방식의 직접 수정)의 시크릿 찾기(#1862).
 * `sandbox.findSecrets`는 샌드박스를 만들 때의 선언만 안다. 세션 중에 studio.yaml에 새로 선언한 시크릿도 찾도록 그 시점의 선언(작업 복사본 ∪ 마지막 체크포인트 ∪ 만들 때)으로 찾는다.
 * 확인하지 못하면 돌려준 찾기가 부르면 던진다(남길 파일이 있을 때만 막는다)
 */
async function checkpointFindSecrets(session: Session): Promise<SecretFinder> {
  const finder = await refreshSessionSecrets(session);
  const stamp = finder.specStamp;
  const root = session.project.root;
  const find: SecretFinder = (text) => finder.find(text);
  // 찾기를 만든 근거(선언을 읽기 전에 잡은 지문)를 찾기와 묶는다(#1879 ③): 커밋 직전에 확인하는 쪽과 찾는 쪽이 같은 파일·같은 경로(`project.root`의 studio.yaml, 링크 자신과 가리키는 곳)를 본다.
  // 지문이 달라졌거나 다시 읽지 못하면 커밋하지 않는다(모르는 입력은 닫는다)
  find.basisUnchanged = async () => {
    if (stamp === undefined || stampUnreadable(stamp)) return false;
    const now = await secretSpecStamp(root);
    return now === stamp && !stampUnreadable(now);
  };
  return find;
}

/**
 * 게이트의 시크릿 누출 검사가 쓸 찾기(#1879). 체크포인트와 같은 선언으로 찾는다. 확인하지 못했으면 부르면 던지는 함수를 돌려준다:
 * 바뀐 파일이 있으면 검증이 끝나지 않아 통과하지 않고, 바뀐 파일이 없으면 부르지 않아 막지 않는다(체크포인트와 같은 규칙).
 * 다만 까닭이 작업 복사본 studio.yaml의 형식 오류 하나뿐이면 구한 값으로 찾는다: 게이트가 그 파일을 다시 읽다 선언 오류로 돌려보내
 * 에이전트가 고칠 수 있다(던지면 요청이 실패로 닫혀 변경이 되돌려진다). 게이트를 지나도 체크포인트의 찾기가 던져 남기지 않는다
 */
async function gateFindSecrets(session: Session): Promise<(text: string) => string[]> {
  const finder = await refreshSessionSecrets(session);
  if (finder.known) return finder.find;
  if (finder.onlyWorkingSpecInvalid) return finder.findKnown;
  return () => {
    throw new Error(GATE_SECRETS_UNKNOWN);
  };
}

/** 체크포인트를 남길 때 HEAD가 있어야 할 곳(이슈 #706). 이 컴퓨터 방식에서만 기억한 체크포인트를 준다 */
function expectedHeadFor(session: Session): string | undefined {
  return untrustedGit() ? session.git?.lastCheckpoint : undefined;
}

/** 작업 복사본의 Git을 기억한 곳에 맞춘 결과(이슈 #699·#706) */
type GitRealignment =
  | { kind: 'same' }
  | { kind: 'unwound'; count: number }
  | { kind: 'restored'; which: string; files: string[]; patch: string; backup?: DiscardBackup }
  | { kind: 'unrestorable'; which: string; error: unknown };

/**
 * 지금 HEAD·브랜치가 기억한 것과 다르면 맞춘다(이슈 #699·#706). 판정은 코어가 한다(ADR-218). allowUnwind가 참이고 같은 브랜치에서 기억한 체크포인트 위에
 * 커밋만 얹었으면 풀어(reset --soft) 변경으로 돌린다 — 그 커밋의 작성자·트레일러는 버려진다. 그 밖(브랜치 전환, 분리된 HEAD,
 * 되감기)이면 바뀐 파일을 보관본으로 남기고 기억한 체크포인트로 되돌린다. 실행을 닫는 일은 부르는 쪽이 한다.
 *
 * 읽기와 행동 사이에 커밋이 끼거나 브랜치가 바뀔 수 있다(N14). 풀거나 되돌린 뒤 끝 상태를 **다시 읽어** 기억과 같을 때만 받아들인다:
 * 풀다가 어긋났으면 되돌리는 쪽으로 다시 맞추고, 되돌린 뒤에도 어긋나 있으면 되돌리지 못한 것이다(읽지 못해도 같다)
 */
async function realignGit(session: Session, remembered: RememberedGit, { allowUnwind }: { allowUnwind: boolean }): Promise<GitRealignment> {
  const state = await session.checkpoints.headState();
  const facts = { rememberedHead: remembered.lastCheckpoint, rememberedBranch: remembered.branch, head: state.head, branch: state.branch, allowUnwind };
  let step = decideRealign(facts);
  // 같은 브랜치에서 HEAD만 다를 때만 기억한 체크포인트가 HEAD의 조상인지 읽는다
  if (step.kind === 'need_ancestor') step = decideRealign({ ...facts, ancestor: await session.checkpoints.isAncestorOf(remembered.lastCheckpoint, state.head) });
  if (step.kind === 'same') return { kind: 'same' };
  // 조상을 읽어 주었는데도 또 읽으라고 하면 알아보지 못한 것이다. 되돌리는 쪽으로 닫는다
  if (step.kind === 'need_ancestor') step = { kind: 'restore', reason: 'rewound' };
  /** 끝 상태를 다시 읽는다. 읽지 못하면 `undefined`(같지 않은 것으로 본다) */
  const reread = async (): Promise<{ head: string; branch: string | undefined } | undefined> => session.checkpoints.headState().then((read) => read, () => undefined);
  let reason: RestoreReason;
  if (step.kind === 'unwind') {
    const count = await session.checkpoints.uncommitTo(remembered.lastCheckpoint).finally(() => pendingFilesCache.invalidate(session.snapshot.id));
    if (alignedAfterAction(remembered, await reread())) {
      if (count > 0) {
        const text = `[jangseung] 작업 복사본에 jangseung이 만들지 않은 커밋 ${count}개가 있어 풀었습니다. jangseung이 검증한 뒤 직접 커밋합니다.`;
        emit(session, { type: 'notice', text, at: new Date().toISOString() });
        (session.terminalNotes ??= []).push(`${text} 터미널에서 git commit 하지 마세요 — jangseung이 커밋합니다.`);
      }
      return { kind: 'unwound', count };
    }
    // 풀던 사이에 브랜치가 바뀌거나 커밋이 끼었다. 풀 수 없는 모양으로 보고 되돌린다
    reason = 'moved_during_action';
  } else {
    reason = step.reason;
  }
  const which = describeRestoreReason(reason, state.branch);
  try {
    const reverted = await session.checkpoints.restoreRememberedHead(remembered).finally(() => pendingFilesCache.invalidate(session.snapshot.id));
    if (!alignedAfterAction(remembered, await reread())) {
      return { kind: 'unrestorable', which, error: new Error('되돌린 뒤에도 HEAD·브랜치가 jangseung이 기억한 것과 다릅니다') };
    }
    return { kind: 'restored', which, ...reverted };
  } catch (error) {
    return { kind: 'unrestorable', which, error };
  }
}

/**
 * 요청을 시작하기 전에 작업 복사본의 Git을 기억한 곳에 맞춘다(이 컴퓨터 방식, 이슈 #706). 맞추지 않고 스튜디오 밖의 수정을
 * 체크포인트로 남기면, 턴 사이에 끼워 넣은 커밋(b-studio의 작성자와 통과 트레일러를 흉내 낸 것) 위에 쌓이고 그 커밋이 기억에
 * 들어간다. 위에 얹은 커밋은 풀어 변경으로 돌리고, 풀 수 없는 모양이면 보관본을 남기고 되돌린다. 되돌리지 못하면 던진다
 */
async function realignGitBeforeRun(session: Session): Promise<void> {
  if (!untrustedGit() || !session.git) return;
  const realigned = await realignGit(session, session.git, { allowUnwind: true });
  if (realigned.kind === 'unrestorable') {
    throw new CheckpointError(gitRealignUnrestorableMessage(realigned.which, describe(realigned.error)));
  }
  if (realigned.kind === 'restored') {
    const text = gitRealignNotice(realigned.which, realigned.files.length, realigned.backup?.id);
    emit(session, { type: 'notice', text, at: new Date().toISOString() });
    (session.terminalNotes ??= []).push(text);
  }
}

/**
 * 작업 복사본 밖에 기억한 Git 상태. 없으면(세션을 만들 때 Git 상태를 읽지 못했거나 기록이 손상됐으면) 확인하지 못한
 * 것이므로 멈춘다 — 확인하지 못한 상태를 통과로 두지 않는다(이슈 #699). 올리기·가져오기·PR이 이 값을 필수로 받는다
 */
function requireGitMemory(session: Session): RememberedGit {
  if (!session.git) {
    throw new CheckpointError('[jangseung] 작업 복사본의 Git 상태를 기억하지 못해 확인하지 못했습니다. 작업 복사본의 git 저장소를 확인한 뒤 다시 시도하세요');
  }
  return session.git;
}

async function saveCheckpoint(
  session: Session,
  runId: string,
  request: string,
  body: string,
  trailers: string[] = [],
  summary?: string,
  requestIsAnswer = false,
  /** 검증한 내용의 지문. 주면 스테이징된 내용이 이것과 같을 때만 커밋한다(다르면 StagedMismatchError) */
  expectStaged?: ReadonlyMap<string, string>,
  /** 검증한 생성 파일(git 추적 밖)의 지문. 주면 생성 파일 기준선도 이것과 같을 때만 남긴다(다르면 StagedMismatchError, #775) */
  expectExcluded?: ReadonlyMap<string, string>,
  /** 커밋이 HEAD에 올라간 순간 그 sha로 부른다(뒤 단계가 던져도 부르는 쪽이 남긴 커밋을 정확히 안다, ADR-212) */
  onCommitted?: (sha: string) => void,
): Promise<void> {
  const head = session.snapshot.checkpoints[0]!.sha;
  // 파일은 그대로여도 데이터만 바꾼 요청은 체크포인트로 남겨야 다음 되돌리기에서 사라지지 않는다
  const dataOnly =
    session.databases.enabled &&
    (await session.checkpoints.pendingFiles()).length === 0 &&
    (await session.databases.changedSince(head, session.stop.signal));
  const changes = await session.checkpoints.pendingChanges();
  const specChanged = changes.some((change) => change.file === SPEC_FILE);
  // studio.yaml 등 생성 파일(ADR-067)은 git 추적 밖이라 pendingChanges에 보이지 않는다. 체크포인트를 남기기 전에
  // 마지막 체크포인트 스냅샷과 따로 비교해 둔다(도그푸딩 마찰 127) — commit()이 체크포인트를 새로 만들면 그 안에서
  // 스냅샷을 알아서 다시 찍으므로, 여기서는 "바뀌었는지"만 먼저 본다
  const excludedChanged = await session.checkpoints.pendingExcludedFiles();
  const subject = session.project.spec.checkpoints.conventionalCommits ? generateCommitSubject(request, changes, summary, { requestIsAnswer }) : `요청: ${request}`;
  const checkpoint = await session.checkpoints.commit(subject, body, {
    allowEmpty: dataOnly,
    findSecrets: await checkpointFindSecrets(session),
    trailers,
    ...(expectStaged ? { expectStaged } : {}),
    ...(expectExcluded ? { expectExcluded } : {}),
    expectedHead: expectedHeadFor(session),
    ...(onCommitted ? { onCommitted } : {}),
  });
  if (!checkpoint) {
    // 추적한 파일은 그대로였지만 생성 파일만 바뀐 성공한 실행도, 그 내용을 마지막 체크포인트 곁에 남긴다(그래야 다음
    // 되돌리기가 이번에 바꾼 내용을 "이전 상태"로 잘못 알지 않는다)
    if (excludedChanged.length > 0) {
      await session.checkpoints.refreshExcludedSnapshot(head, expectExcluded);
      if (excludedChanged.includes(SPEC_FILE)) await reloadSessionProject(session);
    }
    return;
  }
  await saveDatabases(session, checkpoint.sha);
  session.snapshot.checkpoints = [checkpoint, ...session.snapshot.checkpoints];
  // 게이트 기록(Workflow-Passed)을 남긴 체크포인트만 PR 초안이 게이트 기록으로 읽는다. 트레일러는 서버가 방금 만든 것이다
  if (trailers.some((trailer) => trailer.startsWith(`${WORKFLOW_TRAILER}:`))) session.gatedCheckpoints = [...(session.gatedCheckpoints ?? []), checkpoint.sha];
  await rememberGit(session, checkpoint.sha);
  // 게이트를 지나 체크포인트가 됐다. 남긴 에이전트 변경은 이제 검증된 내용이다(ADR-218)
  session.keptAgentChanges = undefined;
  emit(session, { type: 'checkpoint', runId, checkpoint });
  scheduleMergePreview(session);
  scheduleChangeSize(session, checkpoint.sha);
  await noticeIgnoredChanges(session, head, '이번 실행에서 체크포인트에 들어가지 않는 무시된(.gitignore) 파일이 생기거나 바뀌었습니다. 검사 결과에 영향을 줬을 수 있으니 확인하세요');
  // 에이전트가 이번 실행에서 studio.yaml을 바꿨으면(includes·systemPackages·workflow 등) 다음 요청부터 그 선언을 쓴다(도그푸딩 마찰 121)
  if (specChanged || excludedChanged.includes(SPEC_FILE)) await reloadSessionProject(session);
}

/**
 * studio.yaml을 다시 읽어 세션의 project를 바꾼다. 못 읽으면 지금 project를 그대로 두되(도그푸딩 마찰 131), 조용히
 * 넘어가지 않고 대화에 경고를 남긴다 — 그래야 에이전트와 사람이 "옛 설정으로 계속 진행 중"이라는 사실을 놓치지 않는다
 * (전에는 .catch(() => session.project)로 삼켰다). 서비스 선택(offServices, ADR-083)은 파일이 아니라 세션 상태라
 * 다시 읽은 project에 그대로 옮긴다 — 옮기지 않으면 꺼 둔 서비스가 다음 재시작에서 다시 켜진다
 */
async function reloadSessionProject(session: Session): Promise<void> {
  const off = session.project.offServices;
  let reloaded = true;
  session.project = await loadProject(session.project.root).catch((error: unknown) => {
    reloaded = false;
    emit(session, {
      type: 'notice',
      text: `studio.yaml을 다시 읽지 못해 이전 설정으로 계속합니다: ${describe(error)}`,
      at: new Date().toISOString(),
    });
    return session.project;
  });
  if (off) session.project.offServices = off;
  // 카드 실행 맥락이 걸려 있으면 완료 검사를 다시 입힌다(#B6a 수정 1). 다시 읽으면 session.project가 새 객체라
  // 맥락의 완료 검사가 통째로 사라진다. 다시 읽은 workflow를 새 original로 삼고 그 위에 완료 검사를 다시 더한다 —
  // 그래야 나중에 맥락을 지울 때 옛 workflow가 아니라 다시 읽은 workflow로 돌아간다. 못 읽었으면(project가 그대로)
  // 지금까지의 original을 그대로 둔다(이미 입혀진 것을 다시 입혀 중복시키지 않는다)
  const context = session.terminalTaskContext;
  if (context) {
    const original = reloaded ? session.project.spec.workflow : context.original;
    session.project.spec.workflow = withDoneTests(original, context.doneTests);
    session.terminalTaskContext = { ...context, original };
  }
}

/**
 * studio.yaml 형식 오류로 이어서 작업하지 못할 때 사람이 고칠 수 있게 남기는 안내(도그푸딩 마찰 131). 생성 파일
 * (ADR-067)이면 마지막 체크포인트가 남긴 스냅샷(ADR-141) 경로를 알려줘 그 내용으로 되돌릴 수 있게 하고, 스냅샷이
 * 없으면(내 폴더 세션, 아직 스냅샷이 없던 세션) 작업 복사본 경로만 알려준다. 안내를 만들다 실패해도(체크포인트 기록을
 * 못 읽는 등) 원래 오류를 가리지 않도록 조용히 건너뛴다.
 * 자동으로 되돌리지는 않는다 — discardWorkingCopy처럼 project(시크릿 목록)가 있어야 안전하게 버릴 수 있는 범위까지는
 * 아직 다루지 않는다. 자동 복구는 범위가 커서 다음 과제로 남긴다(ADR-144)
 */
async function describeSpecRecoveryHint(checkpoints: CheckpointStore, projectRoot: string): Promise<string> {
  const workPath = path.join(projectRoot, SPEC_FILE);
  try {
    const head = (await checkpoints.list(1))[0];
    if (head) {
      const snapshot = checkpoints.excludedSnapshotFile(head.sha, SPEC_FILE);
      if (await stat(snapshot).then(() => true, () => false)) {
        return `${workPath}을 위 항목에 맞게 직접 고치거나, 마지막 체크포인트(${head.shortSha})의 ${SPEC_FILE}(${snapshot})로 덮어쓴 뒤 다시 이어서 작업하세요.`;
      }
    }
  } catch {
    // 안내를 못 만들어도 원래 오류는 그대로 보여준다
  }
  return `${workPath}을 위 항목에 맞게 직접 고친 뒤 다시 이어서 작업하세요.`;
}

/** revertRun과 같지만, 되돌리지 않고 문서 체크포인트로 남긴 파일(keptDocs)도 돌려준다. 결과 글이 그 파일을 "바뀐 파일 없음"으로 적지 않게 한다(이슈 #992) */
async function revertRunDetailed(
  session: Session,
  runId: string,
  {
    cancelled = false,
    alsoRestart = [],
    hostOnly = false,
    readOnly = false,
  }: {
    cancelled?: boolean;
    alsoRestart?: string[];
    /** 샌드박스를 한 번도 켜지 않은 세션: 작업 복사본만 되돌리고 DB 복원·서비스 재시작은 하지 않는다(컨테이너가 없다). 켜지 않았으니 DB도 이 실행이 바꿀 수 없었다 */
    hostOnly?: boolean;
    /**
     * 아무것도 바꾸지 않겠다는 약속의 읽기만 요청이 위반으로 닫히는 되돌리기(N13, ADR-218). 바뀐 문서도 위반이라 게이트 없이 문서 체크포인트로 지키지 않고 보관본만 남기고 버린다
     * (앞선 변경이 있는 실행에 이어 켜진 읽기만 `readOnlyAfterWork`는 아니다)
     */
    readOnly?: boolean;
  } = {},
): Promise<{ files: string[]; keptDocs: string[] }> {
  // DB 복원 기준점은 문서를 지키기 전의 체크포인트로 고정한다(코어, ADR-018·ADR-131). 문서 체크포인트에는 DB 덤프가 없다
  const dbRestorePoint = dbRestoreBase(session.snapshot.checkpoints[0]!.sha, undefined);
  // 이 컴퓨터 방식에서 HEAD가 기억과 다르면(실행 도중 끼워 넣은 커밋 등) 그 위에서 되돌리지 않는다. 기억한 체크포인트와 다른
  // 부분을 모두 보관본으로 남기고 그 체크포인트로 되돌린다(이슈 #706). 되돌리지 못하면 던진다(되돌리지 못했다고 알린다)
  const untrusted = untrustedGit();
  const realigned: GitRealignment = revertNeedsRealign(untrusted, session.git !== undefined) ? await realignGit(session, session.git!, { allowUnwind: false }) : { kind: 'same' };
  // 순서는 코어가 정한다: 맞추기 → 문서 지키기(읽기만 위반이면 하지 않는다) → 버리기. 모르는 결정은 되돌리지 못한 것이다
  const plan = planRevert(realigned.kind as Aligned, readOnly);
  if (plan.kind === 'fail') throw realigned.kind === 'unrestorable' ? realigned.error : new Error('되돌리기의 순서를 알아보지 못해 되돌리지 못했습니다');
  // 문서는 먼저 지키고(ADR-099), 남은 변경은 되살릴 수 있게 백업한 뒤에 버린다
  const { docsCheckpoint, files, patch, backup, restoredRecords } =
    plan.kind === 'already_restored' && realigned.kind === 'restored'
      ? { docsCheckpoint: undefined, files: realigned.files, patch: realigned.patch, backup: realigned.backup, restoredRecords: [] as string[] }
      : await discardWorkingCopy(session.checkpoints, session.project.root, await checkpointFindSecrets(session), expectedHeadFor(session), plan.kind === 'discard' ? plan.protectDocs : false, (text) => session.sandbox.redact(text));
  // 변경을 버렸으므로 기억한 "바뀐 파일 수"는 틀린 값이다(이슈 #1711)
  pendingFilesCache.invalidate(session.snapshot.id);
  if (restoredRecords.length > 0) emit(session, { type: 'notice', text: verificationRestoredNotice(restoredRecords), at: new Date().toISOString() });
  await noticeIgnoredChanges(session, dbRestorePoint, '되돌렸지만 무시된(.gitignore) 파일은 지우지 않아 남아 있습니다. 다음 검사에 영향을 줄 수 있으니 필요 없으면 지우세요');
  if (docsCheckpoint) {
    session.snapshot.checkpoints = [docsCheckpoint, ...session.snapshot.checkpoints];
    emit(session, { type: 'docs_checkpoint', checkpoint: docsCheckpoint });
  }
  // 되돌리기가 남긴 HEAD(문서 체크포인트 또는 그대로)를 다시 기억한다. 다음 턴 검사가 b-studio 자신의 커밋을 에이전트의 것으로 보지 않게 한다.
  // 이 컴퓨터 방식에서는 b-studio가 만든 문서 체크포인트만 기억에 넣는다. 지금 HEAD를 다시 읽으면 그 사이에 끼어든 커밋이 들어간다(이슈 #706)
  const remember = rememberAfterRevert(docsCheckpoint !== undefined, untrusted);
  if (remember === 'docs_checkpoint' && docsCheckpoint) await rememberGit(session, docsCheckpoint.sha);
  else if (remember === 'reread') await rememberGit(session);
  // 버리는 사이에 커밋이 끼거나 브랜치가 바뀌었을 수 있다(N14). 끝 상태를 다시 읽어 기억과 다르면 기억한 체크포인트(문서 체크포인트를 남겼으면 그것)로 맞춘다
  let again: Extract<GitRealignment, { kind: 'restored' }> | undefined;
  if (untrusted && session.git && realigned.kind !== 'restored') {
    const settled = await realignGit(session, session.git, { allowUnwind: false });
    if (settled.kind === 'unrestorable') throw settled.error;
    if (settled.kind === 'restored') again = settled;
  }
  const finalFiles = again ? [...new Set([...files, ...again.files])].sort() : files;
  const finalPatch = again ? `${patch}${again.patch}` : patch;
  const finalBackup = again?.backup ?? backup;
  // 되돌렸으므로 남긴 에이전트 변경은 이제 없다(ADR-218)
  session.keptAgentChanges = undefined;
  // 실패한 요청이 실행한 마이그레이션과 데이터 변경도 마지막 체크포인트 시점으로 되돌린다(위 dbRestorePoint 기준)
  const database = hostOnly ? { states: [], dependents: [] } : await session.databases.restore(dbRestorePoint, session.stop.signal);
  // 문서 체크포인트가 새로 생겼으면, 복원한(바른) DB 상태를 그 체크포인트의 덤프로도 남겨 다음 되돌리기가
  // 같은 "덤프 없음" 문제를 반복하지 않게 한다(연속 실패 시나리오)
  if (docsCheckpoint) await saveDatabases(session, docsCheckpoint.sha);
  const databaseTouched = database.states.some((state) => state.action === 'restored' || state.action === 'failed');
  const keptDocs = docsCheckpoint?.files ?? [];
  const after = revertTail(finalFiles.length === 0, databaseTouched, alsoRestart.length === 0, hostOnly);
  if (after === 'nothing') return { files: finalFiles, keptDocs };
  // 되돌린 파일에 studio.yaml(생성 파일 포함, 도그푸딩 마찰 127)이 있으면 재시작 전에 project를 다시 읽는다
  if (finalFiles.includes(SPEC_FILE)) await reloadSessionProject(session);
  if (after === 'host_only_report') {
    emit(session, { type: 'reverted', runId, cancelled: cancelled || undefined, files: finalFiles, patch: finalPatch, restarted: [], databases: [], backup: finalBackup });
    return { files: finalFiles, keptDocs };
  }

  const report = await restartServicesFor(
    session.sandbox,
    session.project,
    finalFiles,
    { signal: session.stop.signal, onStatus: (event) => onServiceStatus(session, event) },
    { alsoRestart: [...new Set([...database.dependents, ...alsoRestart])] },
  );
  emit(session, {
    type: 'reverted',
    runId,
    cancelled: cancelled || undefined,
    files: finalFiles,
    patch: finalPatch,
    restarted: report.restarted,
    databases: database.states,
    sync: report.sync,
    backup: finalBackup,
  });
  return { files: finalFiles, keptDocs };
}

/**
 * 체크포인트(since) 뒤에 생기거나 바뀐 무시된 파일을 대화에 알린다(#778). 지우지 않는다. 무시된 파일은 체크포인트에도
 * 되돌리기에도 들지 않아, 테스트 설정 같은 파일이 검사 결과를 바꿔도 보이지 않았다. 목록을 못 읽으면 알리지 않는다(알림일 뿐이다)
 */
async function noticeIgnoredChanges(session: Session, since: string, text: string): Promise<void> {
  const files = await session.checkpoints.ignoredChangedSince(since).catch(() => [] as string[]);
  if (files.length === 0) return;
  const shown = files.slice(0, 20).join(', ');
  emit(session, { type: 'notice', text: `${text}: ${shown}${files.length > 20 ? ` 외 ${files.length - 20}개` : ''}`, at: new Date().toISOString() });
}

/**
 * 로컬 폴더 세션에서 스튜디오 밖(IDE 등)에서 바꾼 파일을 체크포인트로 남긴다.
 * 요청이 실패하거나 취소되면 마지막 체크포인트로 되돌리므로, 그 전에 사람이 고친 파일을 기록에 넣어 지우지 않게 한다
 */
async function saveLocalEdits(session: Session): Promise<Checkpoint | undefined> {
  if (session.snapshot.workspace !== 'local') return undefined;
  const { checkpoint, kept } = await commitLocalEdits(session.checkpoints, await checkpointFindSecrets(session), expectedHeadFor(session), session.keptAgentChanges ?? []);
  // 지금도 바뀌어 있는 남긴 에이전트 변경만 기억에 둔다(커밋됐거나 사람이 되돌린 파일은 뺀다)
  session.keptAgentChanges = kept.length > 0 ? kept : undefined;
  if (!checkpoint) return undefined;
  await saveDatabases(session, checkpoint.sha);
  session.snapshot.checkpoints = [checkpoint, ...session.snapshot.checkpoints];
  await rememberGit(session, checkpoint.sha);
  return checkpoint;
}

/**
 * 검증 게이트 없이 체크포인트로 남긴다. 시크릿 값이 든 파일이 있으면 남기지 않고 오류를 낸다.
 * `kept`는 사람이 한 수정이 아니라 에이전트가 바꿔 검증 없이 남은 파일의 기억이다(ADR-218, N12). 그 파일은 직접 수정으로 커밋하지 않고 변경으로 남겨 다음 게이트가 검증하게 한다.
 * 사람이 그 뒤 같은 파일을 또 고쳤는지는 알 수 없다 — 이름이 맞으면 에이전트 변경으로 본다(닫는 쪽). 돌려주는 `kept`는 지금도 바뀌어 있는 항목만 남긴 기억이다
 */
async function commitLocalEdits(
  checkpoints: CheckpointStore,
  findSecrets: SecretFinder,
  expectedHead?: string,
  kept: readonly string[] = [],
): Promise<{ checkpoint?: Checkpoint; kept: string[] }> {
  const files = await checkpoints.pendingFiles();
  const split = splitLocalEdits(files, kept);
  if (files.length === 0 || split.human.length === 0) return { kept: split.kept };
  // 게이트 기록이 없다는 것을 트레일러로 남긴다(#772)
  const subject = `직접 수정: 파일 ${split.human.length}개`;
  const body = '스튜디오 밖(IDE 등)에서 바꾼 파일입니다. 검증 게이트를 거치지 않았습니다.';
  const trailers = [formatVerifyTrailer('unverified')];
  // 남긴 에이전트 변경이 없으면 지금까지처럼 바뀐 파일 전부를 커밋한다. 있으면 사람의 파일만 골라 커밋하고 나머지는 변경으로 둔다
  const checkpoint =
    split.agent.length === 0
      ? await checkpoints.commit(subject, body, { findSecrets, expectedHead, trailers })
      : await checkpoints.commitPaths(split.human, subject, body, { findSecrets, expectedHead, trailers });
  // 커밋하고 남은 바뀐 파일 중 기억에 있던 것만 남긴다
  return { checkpoint, kept: split.kept };
}

/**
 * 실행이 변경을 되돌리지 못한 채 닫혀 작업 복사본에 남은 바뀐 파일을 "검증 안 된 에이전트 변경"으로 기억한다(내 폴더 세션만, ADR-218, N12).
 * 사람이 한 수정이 아니라 에이전트가 바꾼 것이므로 다음 요청이 직접 수정으로 커밋하지 않는다. 파일 목록을 읽지 못하면 모든 파일로 기억한다(닫는 쪽).
 * 열린 실행이 점유를 쥔 채로 부른다 — 점유가 풀린 뒤에 기억하면 그 사이 요청이 먼저 직접 수정으로 커밋한다
 */
async function keepAgentChanges(session: Session, files?: readonly string[]): Promise<void> {
  if (session.snapshot.workspace !== 'local') return;
  const pending = files ?? (await session.checkpoints.pendingFiles().then((read) => read, () => undefined));
  session.keptAgentChanges = mergeKept(session.keptAgentChanges ?? [], pending ?? [KEPT_UNKNOWN]);
  schedulePersist(session);
}

// ---------------------------------------------------------------------------
// 문서 체크포인트(ADR-096): 요구사항 저장·이슈 발행 사이드카처럼 docs/** 안의 변경만 검증 게이트 없이 체크포인트로
// 남긴다. 문서는 서비스를 재시작하거나 빌드를 깨뜨리지 않으므로 전체 검증(run·test·review…)을 거칠 이유가 없다.
// 그대로 두면 "나눠서 병렬로 하기"가 project 원본에서 레인을 시작해 저장한 요구사항·이슈 번호·발행 기록이 사라지는
// 문제가 있어(docs/가 세션 작업 복사본에 커밋되지 않은 채로 남는다), 저장 직후 여기서 체크포인트로 남긴다.
// ---------------------------------------------------------------------------

/** docs/** 전부(마크다운·JSON 사이드카 모두), 저장소 루트의 *.md, .github/pull_request_template.md만 문서 경로로 인정한다.
 * 규칙 자체는 packages/agent(isDocCheckpointPath)에 두고 여기서는 이름만 studio 쪽 호출부에 익숙한 대로 다시 내보낸다 —
 * buildPullRequest(repository.ts)가 문서 체크포인트를 PR 본문에서 다시 확인할 때도 같은 규칙을 쓴다(ADR-110) */
export function isDocPath(file: string): boolean {
  return isDocCheckpointPath(file);
}

// ---------------------------------------------------------------------------
// 절대 조용히 지우지 않는다(ADR-099): 끝내지 못한 요청이 남긴 변경을 "이어서 작업"이 체크포인트로 되돌리며 버리던
// 중, 문서(docs/requirements.md 등 — 문서 체크포인트 커밋이 실패해 아직 커밋되지 않은 채였다)까지 함께 사라지는
// 사고가 있었다(2026-10-01, docs/troubleshooting.md 50). CheckpointStore.discard()/restore()가 버리기 직전에
// 백업을 남기는 것과 짝을 이뤄, 여기서는 "HEAD로 되돌리는(discard) 경로"에서 문서 경로만 먼저 체크포인트로
// 지킨다 — discard()는 HEAD를 그대로 두고 pending만 지우므로, 미리 커밋한 문서는 되돌린 뒤에도 그대로 남는다.
// restore(sha)로 더 이전 체크포인트로 되돌리는 경로(restoreCheckpoint·원격·기준 브랜치 되돌리기 실패 처리)는
// 문서를 미리 커밋해도 그 커밋 자체가 되돌리는 대상보다 뒤에 있어 함께 사라지므로(오히려 백업에서도 빠져 더
// 나쁘다) 여기서 손대지 않고, CheckpointStore.restore()의 백업만으로 지킨다.
// ---------------------------------------------------------------------------

/**
 * 게이트를 거치지 않고 문서를 체크포인트로 남기는 안전망 앞에서, 작업 복사본의 요구사항 문서에 에이전트가 써넣은 검증 기록
 * (사람 확인, 재확인 판정 필드)을 마지막 체크포인트의 값으로 되돌려 적는다(ADR-157). 안 그러면 게이트가 막은 실행이나 끊긴
 * 실행의 위조 기록이 "문서를 지키는" 체크포인트에 실려 "검증됨(사람 확인)"으로 굳는다. 요구사항 본문 편집은 그대로 둔다.
 * 기준은 마지막 체크포인트에 커밋된 값(화면의 사람 확인은 문서 체크포인트로 커밋되므로 그대로 남는다)이다.
 * 되돌린 내용을 설명하는 줄을 돌려준다(없으면 빈 배열). 문서 체크포인트 커밋이 실패해 아직 커밋되지 않은 채 남은
 * 화면의 사람 확인은 되돌려지므로 화면에서 다시 눌러야 한다 — 대화에 되돌렸다고 남긴다.
 */
/** 프로젝트 루트 아래 폴더가 링크를 끼지 않은 일반 폴더인지(실제 위치가 루트의 실제 위치 + 같은 상대 경로인지) */
function isPlainProjectDirectory(projectRoot: string, relative: string): boolean {
  try {
    return realpathSync(path.join(projectRoot, relative)) === path.join(realpathSync(projectRoot), relative);
  } catch {
    return false;
  }
}

/**
 * 요구사항 문서를 읽는다. 일반 파일이고 상위 폴더에 링크가 없을 때만 읽는다(readProjectFileSync) — 문서 자리나 문서 폴더를
 * 링크로 바꿔 다른 곳의 내용이 요구사항(과 그 안의 사람 확인)으로 읽히지 않게 한다. 없거나 읽을 수 없는 꼴이면 undefined
 */
function readRequirementsDocument(projectRoot: string): string | undefined {
  const read = readProjectFileSync(projectRoot, REQUIREMENTS_FILE);
  return read.kind === 'text' ? read.content : undefined;
}

/**
 * 판정과 저장에 쓰는 요구사항 문서: 작업 복사본의 문서를 읽되, 검증 기록(사람 확인, 재확인 판정 필드)은 마지막 체크포인트에
 * 커밋된 값만 인정한다(ADR-157). 화면에서 남긴 사람 확인은 그 자리에서 문서 체크포인트로 커밋되므로 여기에 들어 있다.
 * 체크포인트 없이 작업 복사본에만 있는 기록은 누가 썼는지 알 수 없다 — 게이트가 막았는데 질문으로 멈춘 실행, 되살린 보관본,
 * 끊긴 실행이 남긴 것일 수 있다. 그런 기록을 그대로 읽으면 체크포인트가 없어도 요구사항이 "검증됨(사람 확인)"으로 보이고,
 * 화면에서 다른 요구사항을 저장할 때 함께 직렬화돼 문서 체크포인트로 굳는다. 본문 편집은 그대로 읽는다.
 */
async function readTrustedRequirementsDocument(session: Session): Promise<string | undefined> {
  const working = readRequirementsDocument(session.project.root);
  if (working === undefined) return undefined;
  const sha = session.snapshot.checkpoints[0]?.sha;
  // 화면이 자주 다시 읽는 자리라, 체크포인트가 바뀌지 않는 동안은 커밋된 문서를 다시 꺼내지 않는다(sha가 같으면 내용도 같다)
  if (sha && session.committedRequirements?.sha !== sha) {
    session.committedRequirements = { sha, content: await session.checkpoints.fileAt(REQUIREMENTS_FILE, sha) };
  }
  const committed = sha ? session.committedRequirements?.content : undefined;
  if (committed === working) return working;
  return hasVerificationTamper(diffVerificationRecords(committed, working)) ? restoreVerificationRecords(committed, working) : working;
}

async function restoreForgedVerificationRecords(checkpoints: CheckpointStore, projectRoot: string): Promise<string[]> {
  if (!(await checkpoints.pendingFiles()).includes(REQUIREMENTS_FILE)) return [];
  const file = path.join(projectRoot, REQUIREMENTS_FILE);
  const read = readProjectFileSync(projectRoot, REQUIREMENTS_FILE);
  if (read.kind === 'missing') return [];
  const committed = await checkpoints.fileAt(REQUIREMENTS_FILE);
  if (read.kind === 'irregular') {
    // 상위 폴더(docs)가 링크면 이 경로로 쓰는 것 자체가 프로젝트 밖을 건드릴 수 있다. 아무것도 쓰지 않고 알리기만 한다 —
    // 요구사항을 읽는 쪽(readRequirementsDocument)도 같은 조건으로 읽지 않으므로 링크 너머의 내용이 검증됨을 만들지는 못한다
    if (!isPlainProjectDirectory(projectRoot, path.dirname(REQUIREMENTS_FILE))) {
      return [`요구사항 문서를 읽을 수 없는 꼴이어서(${read.reason}) 되돌리지 못했습니다. 문서 폴더를 일반 폴더로 되돌려 주세요`];
    }
    // 문서 자리에 링크·FIFO·거대한 파일이 놓였다. 그대로 커밋하면 링크 너머의 내용이 요구사항으로 읽히므로, 그 항목만
    // 치우고(링크는 가리키는 대상이 아니라 링크 자신을 지운다) 마지막 체크포인트의 문서를 일반 파일로 되돌려 놓는다.
    // 확인한 뒤 문서 폴더가 링크로 바뀌거나 지우기가 실패해 링크가 남아 있어도, 지우기와 쓰기가 링크를 따라가지 않으므로 다른 파일을 건드리지 않고 그만둔다
    await removeNoFollowInside(projectRoot, file, REQUIREMENTS_FILE).catch(() => {});
    const rewritten = committed === undefined ? true : await new Workspace(projectRoot).write(REQUIREMENTS_FILE, committed).then(() => true, () => false);
    return [
      rewritten
        ? `요구사항 문서를 읽을 수 없는 꼴이어서(${read.reason}) 마지막 체크포인트의 문서로 되돌렸습니다`
        : `요구사항 문서를 읽을 수 없는 꼴인데(${read.reason}) 치우지 못해 되돌리지 못했습니다. 일반 파일로 되돌려 주세요`,
    ];
  }
  const working = read.content;
  const diff = diffVerificationRecords(committed, working);
  if (!hasVerificationTamper(diff)) return [];
  // 읽은 뒤 커밋된 문서를 꺼내는 사이에 그 자리나 문서 폴더가 링크로 바뀌었으면 따라 쓰지 않고 던진다(되돌리지 못한 문서를 커밋하지 않는다)
  await new Workspace(projectRoot).write(REQUIREMENTS_FILE, restoreVerificationRecords(committed, working));
  return describeVerificationTamper(diff);
}

/** 되돌린 검증 기록을 대화에 알리는 문구 */
function verificationRestoredNotice(lines: readonly string[]): string {
  return `요구사항 문서의 검증 기록을 마지막 체크포인트의 값으로 되돌려 적었습니다. 사람 확인은 화면에서 사람만 남길 수 있습니다 — ${lines.join(' / ')}`;
}

/** discard() 직전에 문서 경로(docs/** 등)만 먼저 체크포인트로 남긴다. 남길 문서가 없으면 아무것도 하지 않는다(undefined) */
async function protectPendingDocsBeforeDiscard(
  checkpoints: CheckpointStore,
  projectRoot: string,
  findSecrets: SecretFinder,
  expectedHead?: string,
): Promise<{ checkpoint?: Checkpoint; restoredRecords: string[] }> {
  const restoredRecords = await restoreForgedVerificationRecords(checkpoints, projectRoot);
  const pending = (await checkpoints.pendingFiles()).filter(isDocPath);
  if (pending.length === 0) return { restoredRecords };
  const checkpoint = await checkpoints.commitPaths(pending, '지키기: 되돌리기 전에 문서를 체크포인트로 남긴다', undefined, {
    findSecrets,
    trailers: [formatVerifyTrailer('docs')],
    expectedHead,
  });
  return { checkpoint, restoredRecords };
}

/**
 * discard()로 되돌리기 전에 문서를 지키고(protectPendingDocsBeforeDiscard), 남은 변경은 discard() 자신이
 * 백업한 뒤에 버리게 한다. resumeSession·revertRun처럼 "HEAD로 되돌리는" 모든 경로가 이 순서를 따른다.
 */
async function discardWorkingCopy(
  checkpoints: CheckpointStore,
  projectRoot: string,
  findSecrets: SecretFinder,
  /** 문서 체크포인트를 남길 때 HEAD가 있어야 할 곳(이슈 #706) */
  expectedHead?: string,
  /** 거짓이면 문서를 먼저 지키지 않는다(읽기만 요청의 위반, N13·ADR-218). 바뀐 문서도 보관본으로만 남기고 버린다 */
  protectDocs = true,
  /** 돌려주는 패치(되돌림 이벤트에 실린다)의 가림. 자르기 전에 한다(#1879). 패치를 쓰지 않는 호출부는 주지 않는다 */
  redact?: (text: string) => string,
): Promise<{ docsCheckpoint?: Checkpoint; files: string[]; patch: string; backup?: DiscardBackup; restoredRecords: string[] }> {
  const { checkpoint: docsCheckpoint, restoredRecords } = protectDocs ? await protectPendingDocsBeforeDiscard(checkpoints, projectRoot, findSecrets, expectedHead) : { checkpoint: undefined, restoredRecords: [] as string[] };
  const { files, patch, backup } = await checkpoints.discard(redact);
  return { docsCheckpoint, files, patch, backup, restoredRecords };
}

/**
 * 문서만 바뀐 변경(요구사항 저장, 이슈 발행·충돌 해결 사이드카 등)을 검증 게이트 없이 체크포인트로 남긴다.
 * paths 중 문서 경로(docs/**, 루트 *.md, .github/pull_request_template.md)가 아닌 것이 하나라도 있으면 아무것도
 * 커밋하지 않고 거부한다(호출하는 쪽의 실수로 코드 변경까지 게이트 없이 커밋되는 구멍을 막는다).
 * paths로 좁혀 커밋하므로(CheckpointStore.commitPaths) 작업 복사본에 다른 변경이 함께 있어도 그 변경은 건드리지
 * 않고 그대로 pending으로 남는다. 범위 안에 바뀐 파일이 없으면 조용히 건너뛴다(undefined).
 * Workflow-Verify 트레일러에 'docs'를 남겨 이 체크포인트가 게이트 통과 증거로 쓰이지 않게 한다(requirements.ts의
 * computeRequirementStatus는 애초에 체크포인트만으로 "검증됨"을 매기지 않지만, 체크포인트 화면이 이
 * 표시로 "문서" 체크포인트를 가볍게 확인·직접 수정과 같은 방식으로 구분해 보여 준다).
 * 다른 화면(문서 탭 등)도 Workspace로 docs/를 쓴 뒤 그대로 재사용할 수 있게 공개한다.
 */
export async function commitWorkingCopyDocs(sessionId: string, paths: readonly string[], message: string): Promise<Checkpoint | undefined> {
  const session = requireSession(sessionId);
  const bad = paths.filter((file) => !isDocPath(file));
  if (bad.length > 0) throw new StudioError(400, `문서 경로가 아니어서 문서 체크포인트로 남기지 않았습니다: ${bad.join(', ')}`);
  if (paths.length === 0) return undefined;
  const checkpoint = await session.checkpoints.commitPaths(paths, message, undefined, {
    findSecrets: await checkpointFindSecrets(session),
    trailers: [formatVerifyTrailer('docs')],
    expectedHead: expectedHeadFor(session),
  });
  if (!checkpoint) return undefined;
  session.snapshot.checkpoints = [checkpoint, ...session.snapshot.checkpoints];
  await rememberGit(session, checkpoint.sha);
  emit(session, { type: 'docs_checkpoint', checkpoint });
  return checkpoint;
}

/**
 * 지금 바뀐 파일 중 문서 경로만 골라 문서 체크포인트로 남긴다. 어떤 문서 파일이 바뀌었는지 미리 모르는 곳(작업
 * 분해가 레인을 시작하기 전 안전망 등)에서 쓴다 — 문서가 아닌 변경은 손대지 않고 그대로 둔다. 바뀐 문서 파일이
 * 없으면 조용히 건너뛴다(undefined).
 */
export async function commitPendingWorkingCopyDocs(sessionId: string, message: string): Promise<Checkpoint | undefined> {
  const session = requireSession(sessionId);
  // 게이트를 거치지 않는 안전망이라 에이전트가 써넣은 검증 기록은 커밋 전에 되돌려 적는다(ADR-157)
  const restoredRecords = await restoreForgedVerificationRecords(session.checkpoints, session.project.root);
  if (restoredRecords.length > 0) emit(session, { type: 'notice', text: verificationRestoredNotice(restoredRecords), at: new Date().toISOString() });
  const pending = (await session.checkpoints.pendingFiles()).filter(isDocPath);
  return commitWorkingCopyDocs(sessionId, pending, message);
}

/** "docs: 요구사항을 정리한다 (R2~R20)"처럼 커밋 메시지에 붙일 범위. 숫자 id가 하나도 없으면 빈 문자열 */
function requirementRangeLabel(ids: readonly string[]): string {
  const numbers = ids.map((id) => /^R(\d+)/.exec(id)?.[1]).filter((value): value is string => value !== undefined).map(Number);
  if (numbers.length === 0) return '';
  const min = Math.min(...numbers);
  const max = Math.max(...numbers);
  return min === max ? ` (R${min})` : ` (R${min}~R${max})`;
}

/** b-studio 세션이 만드는 브랜치 이름. 저장소 화면이 PR 목록에서 b-studio가 만든 브랜치를 찾을 때도 같은 규칙을 쓴다 */
export function sessionBranchName(projectId: string, sessionId: string): string {
  return `b-studio/${projectId}-${sessionId}`;
}

/** branch가 이 프로젝트의 b-studio 세션 브랜치면 그 세션 id, 아니면 undefined */
export function sessionIdFromBranch(projectId: string, branch: string): string | undefined {
  const prefix = `b-studio/${projectId}-`;
  return branch.startsWith(prefix) ? branch.slice(prefix.length) : undefined;
}

// localFolderAllowed는 repo-token.ts에 있다(이 파일과 projects.ts가 서로를 가져오지 않도록, ADR-107).
// 이 파일 밖의 기존 가져오기(@/lib/server/sessions)가 계속 되도록 다시 내보낸다
export { localFolderAllowed };

function assertLocalFolderAllowed(): void {
  if (!localFolderAllowed()) {
    throw new StudioError(403, '내 폴더에서 바로 작업하기는 인증을 끈 개인 PC(JANGSEUNG_AUTH=none)에서만 쓸 수 있습니다. 여러 사람이 쓰는 서버에서는 복사본으로 시작하세요');
  }
}

/**
 * 로컬 폴더 세션이 쓸 폴더를 잡는다. 두 세션이 같은 폴더를 바꾸면 한쪽의 되돌리기가 다른 쪽의 변경을 지우므로 거부한다.
 * sessionId는 이어서 작업하는 세션 자신이다. 돌려준 함수로 푼다. 이 판정은 폴더를 막는 검사다(거부 목록): 같은 폴더인지 알 수 없으면 거절한다
 */
function claimFolder(root: string, sessionId?: string): () => void {
  // 판정은 Rust 레지스트리가 한다. 폴더는 글자가 같거나 폴더의 정체(장치·inode)가 같으면 같은 폴더다(링크로 만든 별칭·끝의 `/`·대소문자만 다른 경로, 트러블슈팅 214)
  return registry.claimFolder(root, sessionId);
}

/** 체크포인트 시점의 데이터베이스 상태를 남긴다. 실패해도 작업은 계속하고 로그로 알린다 */
async function saveDatabases(session: Session, sha: string): Promise<DatabaseState[]> {
  // 샌드박스를 한 번도 켜지 않은 지연 기동 세션은 덤프를 뜰 컨테이너가 없다. 켜는 중(bootPromise)이거나 켜진 뒤에만 뜬다
  if (!session.databases.enabled || !session.bootPromise) return [];
  const states = await session.databases.save(sha, session.stop.signal);
  for (const state of states) {
    emit(session, {
      type: 'log',
      service: state.service,
      text: `[jangseung] ${describeDatabaseState(state)} (체크포인트 ${sha.slice(0, 7)})`,
      at: new Date().toISOString(),
    });
  }
  return states;
}

/**
 * 이 세션의 이전 체크포인트로 되돌린다. 오래 걸리므로 바로 돌아가고 결과는 이벤트로 알린다.
 *
 * 지금(head) 체크포인트를 가리켜도 거부하지 않는다(ADR-131 실측: 세션 5b640fd3). 실행 실패·중단으로 되돌릴 때
 * 파일은 되돌아갔지만(revertRun) 그 전에 이미 적용된 마이그레이션이 DB에 남는 경우가 있었는데, 그때 유일한
 * 출구가 "다른 체크포인트로 되돌리기"뿐이었고 그 체크포인트가 지금(head) 체크포인트이면 "이미 최신
 * 체크포인트입니다"로 막혀 DB를 되돌릴 길이 없었다(사용자가 체크포인트 57cced6으로 되돌리려다 겪은 409).
 * 기존 되돌리기 버튼을 그대로 쓰는 쪽을 택했다 — 새 API·새 화면 대신, CheckpointStore.restore(sha)가 파일이
 * 이미 그 상태면 아무것도 하지 않는 안전한 연산이고 DatabaseBranches.restore도 어긋나지 않았으면 'unchanged'로
 * 조용히 끝나므로, "지금 체크포인트로 되돌리기"를 "DB만 다시 맞추기"의 안전한 특수 경우로 다룰 수 있다.
 * DB를 선언하지 않은 프로젝트는 지금 체크포인트를 가리키면 정말 할 일이 없으므로 그때만 거부한다.
 */
export function restoreCheckpoint(id: string, sha: string): void {
  const session = requireSession(id);
  session.life.claims.checkTask('restore');
  const target = session.snapshot.checkpoints.find((checkpoint) => checkpoint.sha === sha);
  if (!target) throw new StudioError(404, '체크포인트를 찾을 수 없습니다');
  const isHead = target.sha === session.snapshot.checkpoints[0]?.sha;
  if (isHead && !session.databases.enabled) throw new StudioError(409, '이미 최신 체크포인트이고 되돌릴 데이터베이스도 없습니다');

  const ticket = session.life.claims.beginTask('restore');
  mirrorBusy(session);
  emit(session, { type: 'restore_started', checkpoint: target });

  void (async () => {
    let event: StudioEvent;
    try {
      await session.relaying;
      // restore()가 아직 체크포인트로 남기지 않은 변경을 버리기 전에 되살릴 수 있게 백업한다(ADR-099).
      // 지금 체크포인트를 가리켰으면(isHead) 보통 버릴 파일이 없어 이 단계는 사실상 아무것도 하지 않는다
      const { files, backup } = await session.checkpoints.restore(sha);
      // 파일이 바뀐 순간 CLI에 알릴 것을 담아 둔다. 아래 단계에서 실패하거나 스튜디오가 멈춰도 남게 incomplete로 먼저 적는다
      const pending = session.restoreNotice;
      const notice = { sha: target.sha, title: target.message.split('\n')[0]!, files, rewound: !isHead, databases: false, incomplete: true };
      const changed = !isHead || files.length > 0;
      if (changed) noteRestore(session, mergeRestoreNotice(pending, notice));
      // 되돌린 파일에 studio.yaml(생성 파일 포함, 도그푸딩 마찰 127)이 있으면 재시작 전에 project를 다시 읽는다
      if (files.includes(SPEC_FILE)) await reloadSessionProject(session);
      // 파일만 되돌리면 이미 적용된 마이그레이션이 DB에 남아 서비스가 기동하지 못하므로 DB도 같은 시점으로 맞춘다.
      // 어긋나지 않았으면(action: 'unchanged') 아무 것도 하지 않고 조용히 끝난다
      const database = await session.databases.restore(sha, session.stop.signal);
      const report = await restartServicesFor(
        session.sandbox,
        session.project,
        files,
        { signal: session.stop.signal, onStatus: (status) => onServiceStatus(session, status) },
        { alsoRestart: database.dependents },
      );
      session.snapshot.checkpoints = await session.checkpoints.list();
      // 복원이 스스로 맞춘 곳(복원 대상)을 기억한다. 복원이 DB·서비스를 기다리는 사이 끼어든 커밋이 있어도, 지금 HEAD를 다시 읽어 기억하면 그 커밋을 믿게 된다(N11, ADR-218)
      await rememberGit(session, target.sha);
      // 되돌렸으므로 남긴 에이전트 변경은 이제 없다
      session.keptAgentChanges = undefined;
      // 이후 요청이 사라진 변경을 전제로 하지 않도록 다음 요청의 CLI에 알린다. 지금 체크포인트를 가리켜 버린 파일도
      // 되돌린 데이터베이스도 없으면 알릴 것이 없다
      const databases = database.states.some((state) => state.action === 'restored');
      if (changed || databases) noteRestore(session, mergeRestoreNotice(pending, { ...notice, databases, incomplete: false }));
      if (session.snapshot.mode === 'demo') {
        // 데모 시나리오는 앞 단계의 파일을 전제로 하므로, 남은 요청 체크포인트 수에 맞춰 다음 요청을 다시 정한다.
        // 내 폴더 세션의 직접 수정 체크포인트는 요청이 아니므로 세지 않는다
        session.demoIndex = session.snapshot.checkpoints.filter((checkpoint) => checkpoint.message.startsWith('요청: ')).length;
      }
      event = {
        type: 'restored',
        checkpoint: target,
        files,
        restarted: report.restarted,
        databases: database.states,
        sync: report.sync,
        checkpoints: session.snapshot.checkpoints,
        nextDemoRequest: session.snapshot.nextDemoRequest,
        nextDemoQuestion: session.snapshot.nextDemoQuestion,
        backup,
      };
    } catch (error) {
      event = { type: 'restore_failed', checkpoint: target, error: describe(error) };
    }
    // 새로 연결한 브라우저가 실행 중 상태에 멈추지 않도록 이벤트보다 먼저 푼다(이 작업의 표로만 푼다)
    releaseTicket(session, ticket);
    if (!session.stop.signal.aborted) emit(session, event);
  })();
}

/** PR에 연결할 이슈 번호. 생략은 undefined, 잘못된 값은 400이다 */
export function parseIssueInput(value: unknown): number | undefined {
  if (value === undefined || value === null || value === '') return undefined;
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > 10_000_000) {
    throw new StudioError(400, 'issue는 1 이상 10,000,000 이하의 정수여야 합니다');
  }
  return value;
}

/**
 * 요청 본문에서 연결할 이슈 번호 목록을 만든다. 이전 형식 issue(단수)와 issues(배열)를 합치고 중복을 없앤다.
 * 이슈 입력이 아예 없으면 undefined를 돌려줘, 부르는 쪽이 기본값(통합 세션의 하위 이슈)을 쓸지 정하게 한다
 */
export function parseIssueList({ issue, issues }: { issue?: unknown; issues?: unknown }): number[] | undefined {
  if (issue === undefined && issues === undefined) return undefined;
  const list: number[] = [];
  const single = parseIssueInput(issue);
  if (single !== undefined) list.push(single);
  if (issues !== undefined && issues !== null) {
    if (!Array.isArray(issues)) throw new StudioError(400, 'issues는 이슈 번호 배열이어야 합니다');
    for (const value of issues) {
      const parsed = parseIssueInput(value);
      if (parsed === undefined) throw new StudioError(400, 'issues의 각 항목은 1 이상 10,000,000 이하의 정수여야 합니다');
      list.push(parsed);
    }
  }
  return [...new Set(list)];
}

type IssueLookupResult = { ok: true; state: 'open' | 'closed'; title: string } | { ok: false; error: string };

/** 이 개수를 넘는 이슈를 연결하면 한 줄에 전부 나열하지 않고 개수로 요약한다(버그 리포트: 요구사항 20개를 묶은
 * 통합 세션에서 이슈 목록 한 줄이 너무 길었다) */
const SUMMARIZE_ISSUE_LIST_THRESHOLD = 5;

export interface TurnLimitedCommits {
  /** 턴 상한에서 게이트만 통과해 남긴 체크포인트. 오래된 것부터 */
  commits: Array<{ shortSha: string; subject: string }>;
  /** 그 가운데 마지막 것 뒤에, 게이트를 통과하며 끝까지 간 요청이 남긴 체크포인트 수 */
  finishedAfter: number;
}

/**
 * 세션의 커밋(오래된 것부터)에서 턴 상한에 닿아 멈춘 실행이 남긴 체크포인트를 고른다(ADR-131 덧붙임).
 * 표시는 그 커밋의 사실이라 지워지지 않는다. 대신 그 뒤에 끝까지 간 요청이 있는지를 함께 센다 — 이어서 마무리했다면
 * 그 요청이 여기에 잡힌다. 문서 체크포인트와 게이트 기록이 없는 커밋(사람이 직접 고친 것, 가져온 커밋)은 세지 않는다:
 * 그것으로 남은 일이 끝났는지는 플랫폼이 본 적이 없다
 */
export function turnLimitedCommits(commits: ReadonlyArray<Pick<SessionCommit, 'shortSha' | 'subject' | 'incomplete' | 'verify' | 'passedStages'>>): TurnLimitedCommits {
  const last = commits.findLastIndex((commit) => commit.incomplete === 'max_turns');
  return {
    commits: commits.filter((commit) => commit.incomplete === 'max_turns').map(({ shortSha, subject }) => ({ shortSha, subject })),
    finishedAfter: last < 0 ? 0 : commits.slice(last + 1).filter((commit) => commit.passedStages !== undefined && commit.verify !== 'docs').length,
  };
}

/**
 * 미리보기의 확인 목록을 만든다. 세션 없이 계산할 수 있도록 순수 함수로 둔다.
 * 어떤 항목이 false여도 올리기를 막지는 않는다. 사람이 보고 판단한다
 */
export function buildExportChecks({
  issues,
  issueLookups,
  missing,
  uncheckpointed,
  running,
  trackingIssue,
  turnLimited,
}: {
  issues: readonly number[];
  /** 이슈 번호별 원격 조회 결과. 없는 번호는 확인하지 못한 것으로 둔다 */
  issueLookups?: ReadonlyArray<{ issue: number; lookup: IssueLookupResult }>;
  missing: ReadonlyArray<{ shortSha: string; subject: string; stages: readonly string[] }>;
  uncheckpointed: number;
  running: boolean;
  /** 이미 발행한 추적 이슈 번호(있으면). "PR 만들기"가 그 본문을 지금 상태로 다시 쓴다는 사실만 알려준다 —
   * 미리보기는 원격에 아무것도 쓰지 않는다(안내만 한다) */
  trackingIssue?: number;
  /** 턴 상한에서 게이트만 통과해 남긴 체크포인트(turnLimitedCommits). 하나도 없으면 줄을 만들지 않는다 */
  turnLimited?: TurnLimitedCommits;
}): ExportPreview['checks'] {
  const checks: ExportPreview['checks'] = [
    {
      id: 'issue_linked',
      ok: issues.length > 0,
      detail:
        issues.length === 0
          ? '이슈 번호를 넣지 않았습니다. 선택 사항입니다'
          : issues.length > SUMMARIZE_ISSUE_LIST_THRESHOLD
            ? `이슈 ${issues.length}개를 PR에 연결합니다: ${issues.map((number) => `#${number}`).join(', ')}`
            : `${issues.map((number) => `#${number}`).join(', ')} 이슈를 PR에 연결합니다`,
    },
  ];

  if (issues.length === 0) {
    checks.push({ id: 'issue_open', ok: 'unknown', detail: '이슈 번호를 넣으면 원격 이슈 상태를 확인합니다' });
  } else {
    const parts = issues.map((issue) => {
      const lookup = issueLookups?.find((entry) => entry.issue === issue)?.lookup;
      if (lookup?.ok) return { issue, ok: lookup.state === 'open', title: lookup.title };
      return { issue, ok: 'unknown' as const, reason: lookup?.error ?? '알 수 없는 오류' };
    });
    const closed = parts.filter((part): part is { issue: number; ok: false; title: string } => part.ok === false);
    const unknown = parts.filter((part): part is { issue: number; ok: 'unknown'; reason: string } => part.ok === 'unknown');
    const ok: boolean | 'unknown' = unknown.length > 0 ? 'unknown' : closed.length === 0;
    // 많은 이슈가 전부 열려 있으면 한 줄로 요약하고, 문제가 있으면(닫힘·확인 못함) 그 이슈만 짚어 보여준다 —
    // 열려 있는 이슈까지 전부 나열하지 않는다(19개를 전부 적으면 오히려 무엇이 문제인지 묻힌다)
    const detail =
      ok === true
        ? issues.length > SUMMARIZE_ISSUE_LIST_THRESHOLD
          ? `연결한 이슈 ${issues.length}개 모두 열려 있습니다`
          : parts.map((part) => `#${part.issue} ${(part as { title: string }).title} (열림)`).join(', ')
        : [
            closed.length > 0 ? `닫힘: ${closed.map((part) => `#${part.issue} ${part.title}`).join(', ')}` : '',
            unknown.length > 0 ? `확인 못함: ${unknown.map((part) => `#${part.issue}(${part.reason})`).join(', ')}` : '',
          ]
            .filter(Boolean)
            .join(' · ');
    checks.push({ id: 'issue_open', ok, detail });
  }

  checks.push({
    id: 'stages_passed',
    ok: missing.length === 0,
    detail: missing.length === 0 ? '모든 커밋이 필수 단계를 통과했습니다' : `필수 단계 기록이 없는 커밋 ${missing.length}개가 있습니다`,
  });
  if (turnLimited && turnLimited.commits.length > 0) {
    const list = turnLimited.commits.map((commit) => commit.shortSha).join(', ');
    checks.push(
      turnLimited.finishedAfter === 0
        ? {
            id: 'turn_limit',
            ok: false,
            detail: `턴 상한에 닿아 멈춘 실행이 남긴 체크포인트(${list})가 있고, 그 뒤에 끝까지 간 요청이 없습니다. 게이트는 통과했지만 요청이 끝나지 않았을 수 있습니다. 변경 내용을 확인하거나 이어서 마무리한 뒤 올리세요`,
          }
        : {
            id: 'turn_limit',
            ok: 'unknown',
            detail: `턴 상한에 닿아 멈춘 실행이 남긴 체크포인트(${list}) 뒤에 끝까지 간 요청이 ${turnLimited.finishedAfter}건 있습니다. 그 요청이 남은 일을 마무리했는지는 확인하지 못합니다`,
          },
    );
  }
  checks.push({
    id: 'uncheckpointed_changes',
    ok: uncheckpointed === 0,
    detail: uncheckpointed === 0 ? '체크포인트 밖 변경이 없습니다' : `체크포인트로 남기지 않은 변경 ${uncheckpointed}개가 있습니다. 올리기 전에 체크포인트로 남겨야 합니다`,
  });
  checks.push({
    id: 'running',
    ok: !running,
    detail: running ? '작업이 진행 중입니다. 끝난 뒤에 올릴 수 있습니다' : '진행 중인 작업이 없습니다',
  });
  if (trackingIssue !== undefined) {
    checks.push({ id: 'tracking_issue_refresh', ok: true, detail: `PR을 만들면 요구사항 추적 이슈 #${trackingIssue} 본문 표를 지금 상태로 다시 씁니다` });
  }
  return checks;
}

const CHECKLIST_STATUS_ICON: Record<ChecklistStatus, string> = { pass: '✓', warn: '!', fail: '✗', skip: '–' };

/**
 * PR 본문에 "올리기 전 점검"(저장소 탭의 SubmissionPanel과 같은 점검표, submissionReport) 요약을 덧붙인다.
 * 점검을 다시 계산하지 않고 그 결과(통과 수·항목별 한 줄 이유)만 옮긴다(ADR-107) — 저장소 탭 어디에서 PR을 만들든
 * 본문이 같아야 한다(pullRequestDraft가 미리보기·실제 생성에 함께 쓰는 것과 같은 이유)
 */
export function buildChecklistAddendum(report: SubmissionReport): string {
  const lines = report.items.map((item) => `- ${CHECKLIST_STATUS_ICON[item.status]} ${item.title}: ${item.reason}`);
  return `\n\n## 올리기 전 점검 ${formatSubmissionScore(report)}\n\n${lines.join('\n')}`;
}

/** 미리보기와 실제 생성이 어긋나지 않도록 PR 제목·본문을 한 곳에서 만든다 */
async function pullRequestDraft(
  session: Session,
  issues: readonly number[],
  planRequirementIds: readonly string[] = [],
  { assumePushed = false }: { assumePushed?: boolean } = {},
): Promise<PullRequestDraft & { info: RepositoryInfo; target: PullRequestTarget; targetError?: string; commits: SessionCommit[] }> {
  const info = (await session.checkpoints.repository())!;
  // 기억한 Git 상태를 확인한다. 없으면(확인하지 못했으면) PR 대상을 확인하지 못한 것이므로 멈춘다(이슈 #699)
  const remembered = session.git;
  if (!remembered) throw new StudioError(409, '작업 복사본의 Git 상태를 기억하지 못해 PR 대상을 확인하지 못했습니다. 작업 복사본의 git 저장소를 확인한 뒤 다시 시도하세요');
  // PR의 대상 브랜치를 원격에 물어 정한다. 기준 브랜치가 원격에 없으면 원격의 기본 브랜치가 대상이 된다.
  // 원격에 닿지 못하면 예전처럼 기준 브랜치를 그대로 쓰고, 미리보기가 "확인하지 못함"으로 알린다
  let targetError: string | undefined;
  const target = await session.checkpoints.pullRequestTarget(remembered).catch((error: unknown): PullRequestTarget => {
    targetError = describe(error);
    return { base: info.base };
  });
  const commits = await session.checkpoints.sessionCommits();
  // 지금 세션 HEAD에서 검증됨이고 이번 세션 범위 안인 요구사항(ADR-115, ADR-092 개정) — 제목·Closes·
  // Implements가 모두 이 기준을 쓴다
  const { refs, closedIssues, closesTracking } = await verifiedRequirementSummary(session, commits, info, planRequirementIds);
  // Closes는 본문 맨 위(buildPullRequest의 issues 인자)가 책임지므로, 여기서는 Implements: Rn@revN만 덧붙인다 —
  // 같은 이슈 번호를 두 번 Closes로 적지 않는다(버그 리포트: Closes #20이 본문에 두 번 나왔다)
  const requirementsAddendum = buildRequirementsAddendum(refs, { includeCloses: false });
  // 검증됐지만 이슈가 이미 닫혀 있는 요구사항(이전 세션의 PR이 머지되며 자동으로 닫힌 이슈 등)은 Closes로
  // 다시 올리지 않고 "관련:"으로만 가리킨다(버그 리포트: 머지돼 닫힌 이슈 19개가 그대로 Closes로 다시 올라왔다)
  // — 이미 위 issues 인자에 들어 있으면(사람이 직접 골랐으면) 다시 적지 않는다
  const relatedClosed = [...new Set(closedIssues)].filter((issue) => !issues.includes(issue));
  // 요구사항을 이슈로 발행했으면(ADR-092) 추적 이슈도 가리킨다. 이 PR이 연결하는 이슈들이 추적 이슈의 남은
  // 마지막 열린 하위 이슈면 추적 이슈도 함께 닫고(Closes), 아니면 "관련:" 줄로 PR에서 추적 이슈로 돌아갈 수
  // 있게 한다(이미 위 Closes 목록에 들어 있으면 — 사람이 직접 추적 이슈를 골랐으면 — 다시 적지 않는다)
  const tracking = await publishedTrackingIssue(session.project.root).catch(() => undefined);
  const trackingRelated = tracking && !closesTracking && !issues.includes(tracking.issue) ? tracking.issue : undefined;
  const trackingClosesAddendum = tracking && closesTracking && !issues.includes(tracking.issue) ? `\n\nCloses #${tracking.issue}` : '';
  // "관련: #16"·"관련: #19"처럼 같은 접두를 줄마다 반복해 붙이면 PR 본문이 지저분해진다(버그 리포트) — 닫힌
  // 하위 이슈·추적 이슈를 한 줄 "관련: #16, #19"로 합친다(GitHub는 한 줄에 여러 #n이 있어도 전부 링크한다).
  // `Closes`는 GitHub가 한 줄에 여러 개를 다루는 방식이 `관련:`과 달라 건드리지 않는다
  const relatedIssues = trackingRelated !== undefined ? [...relatedClosed, trackingRelated] : relatedClosed;
  const relatedAddendum = relatedIssues.length > 0 ? `\n\n관련: ${relatedIssues.map((issue) => `#${issue}`).join(', ')}` : '';
  // 올리기 전 점검표 요약(ADR-107, 56번 버그: "올리기 전 점검" 탭에서 PR을 만들어도 본문이 같은 점검을 보여 준다).
  // assumePushed(previewExport만 true로 준다, 버그 리포트 84): 미리보기는 아직 올리지 않은 채로 점검을 계산해
  // "작업 트리·원격"이 경고로 남는데, 실제로 PR을 만들면 그 사이 올라가 그 항목만 통과로 바뀐다 — 미리보기
  // 본문이 실제로 만든 PR 본문과 같은 점검 결과를 보이도록, 미리보기도 "곧 올릴 것"을 미리 반영해 계산한다
  const checklistAddendum = await submissionReport(session.snapshot.id, { assumePushed })
    .then((report) => buildChecklistAddendum(report))
    .catch(() => '');
  // 덧붙임을 본문과 함께 넘겨 같은 길이 예산 안에서 만든다(이슈 #663). 예전에는 본문을 먼저 한도에서 자르고 그 뒤에
  // 덧붙임을 붙였고, PR을 만들 때 한 번 더 잘려 요구사항 줄과 점검표가 요청이 많은 세션의 PR에서 통째로 빠졌다
  const draft = buildPullRequest({
    projectName: session.project.spec.name,
    base: target.base,
    missingBase: target.missingBase,
    branch: info.branch,
    commits,
    issues,
    requirementIds: refs.map((ref) => ref.id),
    requiredStages: workflowStages(session.project),
    appendix: `${requirementsAddendum}${relatedAddendum}${trackingClosesAddendum}${checklistAddendum}`,
    // 영향 범위·중점 리뷰 항목 절: 모델을 부르지 않고 커밋의 파일·본문 기록과 서비스·보호 경로 선언에서 만든다(미리보기와 실제 생성이 같은 본문을 쓴다)
    impact: pullRequestImpactFor(session.project, commits, session.gatedCheckpoints ?? []),
  });
  return { info, target, targetError, commits, ...draft };
}

/** 기준 브랜치가 원격에 없고 원격의 기본 브랜치도 알 수 없어 PR을 열 대상이 없는 경우 */
function hasNoPullRequestTarget(target: PullRequestTarget): boolean {
  return target.missingBase !== undefined && target.missingBase === target.base;
}

/** 미리보기의 "PR 대상 브랜치" 확인 줄. 기준 브랜치가 원격에 있으면 줄을 두지 않는다 */
export function pullRequestTargetCheck(target: PullRequestTarget, targetError?: string): ExportPreview['checks'][number] | undefined {
  if (targetError !== undefined) {
    return { id: 'base_on_remote', ok: 'unknown', detail: `기준 브랜치(${target.base})가 원격에 있는지 확인하지 못했습니다: ${targetError}` };
  }
  if (target.missingBase === undefined) return undefined;
  if (hasNoPullRequestTarget(target)) {
    return { id: 'base_on_remote', ok: false, detail: `기준 브랜치(${target.missingBase})가 원격에 없고 원격의 기본 브랜치도 알 수 없습니다. 브랜치는 올라가지만 PR은 만들 수 없습니다` };
  }
  return {
    id: 'base_on_remote',
    ok: false,
    detail: `기준 브랜치(${target.missingBase})가 원격에 없습니다. PR의 대상은 원격의 기본 브랜치(${target.base})이고, ${target.missingBase}에만 있는 커밋도 함께 들어갑니다`,
  };
}

/**
 * 미리보기가 연결할 이슈들의 열림·닫힘을 확인한다. GitHub·Gitea는 목록 조회 한 번으로 끝내고(저장소 탭이
 * 쓰는 토큰 캐시(cachedRepositoryToken, ADR-107)를 재사용 — 버그 리포트: fetchIssue가 토큰을 안 받아
 * JANGSEUNG_GITHUB_TOKEN이 없으면 매번 실패했다), 그 목록에 없는 번호(여러 페이지에 걸치는 경우)나
 * GitLab은 이슈별로 따로 확인한다(그래도 병렬로, 순서대로 하나씩 묻지 않는다).
 */
async function lookupIssues(remote: RemoteLocation, issues: readonly number[], token: string | undefined): Promise<Array<{ issue: number; lookup: IssueLookupResult }>> {
  if (issues.length === 0) return [];
  const byNumber = new Map<number, IssueLookupResult>();
  if (remote.kind === 'github' || remote.kind === 'gitea') {
    try {
      for (const item of await listIssues(remote, { state: 'all', token })) byNumber.set(item.number, { ok: true, state: item.state, title: item.title });
    } catch {
      // 목록 조회가 실패해도(토큰 없음 등) 아래에서 이슈별로 다시 시도해 이유를 남긴다
    }
  }
  return Promise.all(
    issues.map(async (issue) => {
      const cached = byNumber.get(issue);
      if (cached) return { issue, lookup: cached };
      const lookup = await fetchIssue(remote, issue, { token }).then(
        (result): IssueLookupResult => ({ ok: true, state: result.state, title: result.title }),
        (error: unknown): IssueLookupResult => ({ ok: false, error: describe(error) }),
      );
      return { issue, lookup };
    }),
  );
}

/**
 * 올리기 전 미리보기. 제목·본문과 확인 목록(이슈 연결·원격 이슈 상태·누락 단계·체크포인트 밖 변경)을 돌려준다.
 * 누락을 보여 주기만 하고 막지는 않는다. 실제 생성은 exportSession이 같은 함수로 본문을 다시 만들어 한다
 */
export async function previewExport(
  id: string,
  { issues = [], planRequirementIds = [] }: { issues?: readonly number[]; planRequirementIds?: readonly string[] } = {},
): Promise<ExportPreview> {
  const session = requireSession(id);
  if (!session.snapshot.repository) throw new StudioError(409, '원본 프로젝트가 Git 저장소가 아니어서 올릴 곳이 없습니다');

  // assumePushed: true(버그 리포트 84) — 미리보기는 아직 올리지 않았지만, "PR 만들기"를 누르면 먼저 올리고 나서
  // 이 본문을 다시 계산하므로(exportSession) 작업 트리가 깨끗한 한 점검표의 "작업 트리·원격" 항목은 실제로
  // 만들어질 본문과 같이 통과로 보여야 미리보기 ≡ 실제 본문이 유지된다
  const { info, title, body, missing, target, targetError, commits } = await pullRequestDraft(session, issues, planRequirementIds, { assumePushed: true });
  const remote = parseRemote(info.remoteUrl);
  // PR 생성(exportSession)과 같은 토큰을 먼저 찾아 이슈 확인에도 그대로 쓴다(ADR-107) — 이슈 조회만 토큰 없이
  // 돌다 실패하고 PR 생성은 되던 어긋남을 막는다
  const token = await repositoryPullRequestToken(remote);
  const issueLookups = await lookupIssues(remote, issues, token);
  // 추적 이슈를 이미 발행했으면(ADR-092) "PR 만들기"가 그 본문을 갱신할 거라는 사실만 안내한다 — 미리보기는
  // 원격에 아무것도 쓰지 않는다(읽기만 한다)
  const trackingIssue = await publishedTrackingIssue(session.project.root).catch(() => undefined);

  const targetCheck = info.pullRequestUrl ? undefined : pullRequestTargetCheck(target, targetError);
  return {
    title,
    body,
    canCreate: canCreatePullRequest(remote, process.env, token) && !hasNoPullRequestTarget(target),
    existingPullRequest: info.pullRequestUrl,
    issues: [...issues],
    checks: [
      ...(targetCheck ? [targetCheck] : []),
      ...buildExportChecks({
        issues,
        issueLookups,
        missing,
        uncheckpointed: (await session.checkpoints.pendingFiles()).length,
        running: session.snapshot.running,
        trackingIssue: trackingIssue?.issue,
        turnLimited: turnLimitedCommits(commits),
      }),
    ],
    review: { auto: session.project.spec.review.auto, maxRounds: session.project.spec.review.maxRounds },
  };
}

/**
 * "저장소" 탭의 "올리기 전 점검" 하위 탭(ADR-080, ADR-087)의 점검표. 요구사항·테스트·실행·환경 변수·데이터·비밀 값·
 * 커밋 기록·작업 트리/원격·문서를 한 번에 확인한다. 실제 점검 규칙은 세션을 모르는 순수 함수(lib/submission-checklist.ts)에
 * 있고, 여기서는 세션이 들고 있는 프로젝트 폴더·체크포인트·저장소 상태를 그 함수가 받는 모양으로 조립하기만 한다
 */
/** compose 파일에 DB 이미지(postgres·mysql·mariadb·mongo 등)를 쓰는 서비스가 있는지 */
async function composeHasDatabase(composePath: string): Promise<boolean> {
  const text = await readFile(composePath, 'utf8').catch(() => '');
  return /^\s*image:\s*["']?[^\s"']*\b(postgres|postgis|timescaledb|mysql|mariadb|mongo|mongodb)\b/im.test(text);
}

export async function submissionReport(id: string, { assumePushed = false }: { assumePushed?: boolean } = {}): Promise<SubmissionReport> {
  const session = requireSession(id);
  const services: ChecklistService[] = session.project.managed.map(([name, service]) => ({
    name,
    template: service.template,
    path: service.path,
    port: service.port,
  }));
  const [pendingFilesCount, commits, repository, testServices] = await Promise.all([
    session.checkpoints.pendingFiles().then((files) => files.length),
    session.checkpoints.sessionCommits(),
    session.checkpoints.repository(),
    Promise.all(session.project.managed.map(([name]) => buildTestServiceView(session, name))),
  ]);
  return buildSubmissionChecklist({
    root: session.project.root,
    services,
    // studio.yaml의 databases(스냅샷 대상)만 보면 compose에서 가져온 mysql·mongo를 놓친다. compose 파일의 DB 이미지도 본다
    hasDatabase: session.project.databases.length > 0 || (await composeHasDatabase(session.project.composePath)),
    // 문서 체크포인트는 통과한 단계를 남기지 않는다. 그 앞의 코드 체크포인트가 통과시킨 단계를 본다(ADR-156)
    latestPassedStages: evidenceBaseCheckpoint(session.snapshot.checkpoints)?.passedStages,
    pendingFilesCount,
    repository: repository && { hasRemote: true, pushed: repository.pushedSha === session.snapshot.checkpoints[0]?.sha },
    commits: commits.map((commit) => ({ subject: commit.subject, stat: commit.stat ?? { insertions: 0, deletions: 0 }, filesChanged: commit.files.length })),
    // 명세 탭이 지금 계산한 상태를 넘긴다. 이 점검은 "지금 작업 복사본을 내보내도 되는가"를 묻는 곳이라 strict로 평가해,
    // 에이전트 실행 중이라도 미체크포인트 변경이 있으면 테스트 기록을 근거로 치지 않는다. 요구사항 파일을 못 읽으면 점검표가 파일의 상태 줄로 대신한다
    requirements: await getSessionRequirements(id, { strict: true })
      .then((snapshot) => snapshot.requirements.map(({ id: requirementId, title, priority, status, verifiedBy }) => ({ id: requirementId, title, priority, status, verifiedBy })))
      .catch(() => undefined),
    // 게이트가 test 단계를 통과한 기록이 없어도, 테스트 탭에서 지금 체크포인트(HEAD)에 직접 돌린 결과가 있으면
    // 증거로 센다(버그 리포트: "전체 실행"으로 백엔드·프런트엔드 모두 통과했는데 "확인 필요"로 남던 문제)
    testEvidence: buildChecklistTestEvidence(testServices, evidenceBaseCheckpoint(session.snapshot.checkpoints)?.sha, pendingFilesCount),
    assumePushed,
  });
}

/** 체크포인트를 세션 브랜치로 올리고, 원하면 PR을 만든다. 몇 초면 끝나므로 결과를 바로 돌려준다 */
export async function exportSession(
  id: string,
  {
    pullRequest,
    issues = [],
    review,
    planRequirementIds = [],
  }: {
    pullRequest: boolean;
    issues?: readonly number[];
    /** 생략하면 studio.yaml의 review.auto를 따른다(화면 체크박스가 명시하면 그 값) */
    review?: boolean;
    planRequirementIds?: readonly string[];
  },
): Promise<ExportResult> {
  const session = requireSession(id);
  if (!session.snapshot.repository) throw new StudioError(409, '원본 프로젝트가 Git 저장소가 아니어서 올릴 곳이 없습니다');
  // 판정은 코어가 한다: 바쁘면 "작업이 끝난 뒤에", 이미 올리는 중이면 "이미 올리는 중입니다"
  const exportTicket = session.life.claims.beginExport();
  mirrorBusy(session);
  try {
    // main 따라잡기(ADR-076): 기준 브랜치가 앞서 있고 깨끗하게 병합할 수 있으면 올리기 전에 조용히 먼저 따라잡는다
    await autoCatchUpBase(session);
    // 기억한 Git 상태를 확인한다. 없으면(확인하지 못했으면) 통과로 두지 않고 멈춘다(이슈 #699)
    let remembered: RememberedGit;
    try {
      remembered = requireGitMemory(session);
    } catch (error) {
      throw new StudioError(409, describe(error));
    }
    const pushed = await session.checkpoints.push(remembered).catch((error: unknown) => {
      // git 명령 자체가 실패하면(인증, 네트워크) 원격 문제이고, 나머지는 지금 상태로는 올릴 수 없다는 뜻이다
      const gitFailure = error instanceof CheckpointError && error.message.startsWith('git ');
      throw new StudioError(gitFailure ? 502 : 409, describe(error));
    });

    const info = (await session.checkpoints.repository())!;
    // PR 만들기 직전에 한 번 더 확인한다(위 push도 #remoteGit 안에서 확인하지만, 여기서는 사람이 고친 것이 있으면 그대로 멈춘다).
    // 올릴 브랜치·원격 주소는 저장소 설정(b-studio.branch, remote.origin.url)이 아니라 기억한 값에서 읽는다(이슈 #699)
    await session.checkpoints.assertTrustedGit(remembered).catch((error: unknown) => {
      throw new StudioError(409, describe(error));
    });
    const trustedBranch = remembered.branch;
    const trustedRemoteUrl = remembered.originUrl ?? info.remoteUrl;
    let created: ExportResult['pullRequest'];
    let pullRequestError: string | undefined;
    let pullRequestUpdateWarning: string | undefined;
    // 이번 export로 PR을 "새로" 연결했는지(브랜드 뉴 생성이거나, 올리기 전엔 몰랐던 원격 PR을 이번에 처음 찾아
    // 연결한 경우) — 자동 리뷰를 처음부터 시작할지(runReviewRound), 이미 하던 리뷰를 새 커밋만큼만 이어갈지
    // (continueReviewAfterNewCommits) 가른다. 아래 두 분기가 배타적이라(PR이 이미 있었는지로 나눈다) 상호
    // 혼동 없이 하나만 참이다
    let newlyConnectedPullRequest = false;
    if (pullRequest && !info.pullRequestUrl) {
      try {
        const { title, body, target } = await pullRequestDraft(session, issues, planRequirementIds);
        if (hasNoPullRequestTarget(target)) {
          throw new Error(`기준 브랜치(${target.base})가 원격에 없고 원격의 기본 브랜치도 알 수 없어 PR을 만들지 않았습니다. 브랜치는 올라갔습니다`);
        }
        const remote = parseRemote(trustedRemoteUrl);
        // 미리보기(canCreate)가 "만들 수 있다"고 본 것과 같은 토큰으로 실제로 만든다(ADR-107)
        const token = await repositoryPullRequestToken(remote);
        // 본문을 b-studio 관리 영역 마커로 감싸 만든다(버그 리포트 85) — 다음에 같은 PR에 새 커밋이 올라가도
        // 이 마커 사이만 다시 쓰고, 사람이 PR 설명에 마커 밖으로 보탠 내용은 건드리지 않는다
        const result = await createPullRequest(remote, { title, body: mergeManagedPullRequestBody(undefined, body), base: target.base, branch: trustedBranch }, { token });
        await session.checkpoints.recordPullRequest(result.url);
        created = { url: result.url, created: result.created };
        newlyConnectedPullRequest = true;
      } catch (error) {
        // 브랜치는 이미 올라갔으므로 실패 이유를 알리고, 작성 페이지 링크로 직접 만들 수 있게 한다
        pullRequestError = describe(error);
      }
    } else if (pullRequest && info.pullRequestUrl) {
      // 이미 열려 있던 PR에 이번 export로 커밋을 더 올렸다 — 본문을 지금 상태(새 커밋·점검표)로 다시 쓴다
      // (버그 리포트 85: PR을 다시 만들 때 본문이 첫 커밋 그대로였다). 제목은 사람이 GitHub에서 바꿨을 수 있어
      // 건드리지 않는다. 실패해도 경고만 남기고 push·PR 자체는 이미 끝난 것으로 본다
      try {
        const { body } = await pullRequestDraft(session, issues, planRequirementIds);
        const remote = parseRemote(trustedRemoteUrl);
        const token = await repositoryPullRequestToken(remote);
        const number = parsePullRequestNumber(info.pullRequestUrl);
        if (number === undefined) throw new Error('PR 주소에서 번호를 읽지 못했습니다');
        await updatePullRequestBody(remote, number, body, { token });
        created = { url: info.pullRequestUrl, created: false, updated: true };
      } catch (error) {
        pullRequestUpdateWarning = describe(error);
      }
    }
    // PR을 만들라고 했으면(이미 열려 있던 PR에 커밋만 더 올린 경우도 포함) 추적 이슈 본문도 지금 상태로 다시 쓴다.
    // 실패해도 경고만 남기고 PR 만들기 결과 자체는 그대로 돌려준다(위 pullRequestError와 독립된 문제다)
    const requirementsTrackingWarning = pullRequest ? await refreshTrackingIssueAfterExport(session) : undefined;

    const repository = (await describeRepository(session.checkpoints, session.sourceDirtyFiles))!;
    session.snapshot.repository = repository;
    const result: ExportResult = {
      repository,
      sha: pushed.sha,
      commits: pushed.commits,
      forced: pushed.forced,
      pullRequest: created,
      pullRequestError,
      pullRequestUpdateWarning,
      issues: created && issues.length > 0 ? [...issues] : undefined,
      requirementsTrackingWarning,
    };
    emit(session, { type: 'exported', ...result });
    // 이번에 이 세션이 PR을 새로 연결했고(이미 있던 PR을 이어서 쓰는 export가 아니고) 설정이 켜져 있으면 AI 리뷰를 자동으로 시작한다(ADR-074).
    if (newlyConnectedPullRequest && (review ?? session.project.spec.review.auto)) {
      void runReviewRound(id).catch((error: unknown) => console.error('[b-studio] AI 리뷰 자동 시작 실패', describe(error)));
    } else if (pullRequest && info.pullRequestUrl && (review ?? session.project.spec.review.auto)) {
      // 이미 열려 있던 PR에 새 커밋이 쌓였다 — 처음부터 다시 돌리지 않고(사람이 이미 확인한 라운드는 그대로
      // 두고) 그 뒤 범위만 리뷰 라운드를 이어 돈다(버그 리포트 86). 리뷰를 한 번도 돌린 적 없거나 새 커밋이
      // 없으면 continueReviewAfterNewCommits 안에서 조용히 아무 일도 하지 않는다(돌 일이 없다)
      void continueReviewAfterNewCommits(id).catch((error: unknown) => console.error('[b-studio] 새 커밋에 대한 AI 리뷰 이어가기 실패', describe(error)));
    }
    return result;
  } finally {
    session.life.claims.releaseExport(exportTicket);
    mirrorBusy(session);
  }
}

/** PR 자동 리뷰 라운드(ADR-074)의 고침 요청 대기 시간 상한. 계획 실행의 레인 시간 상한(task-plans.ts RUN_TIMEOUT_MS)과 같다 */
const REVIEW_FIX_TIMEOUT_MS = 30 * 60_000;

/** 세션의 원래 요청 문구들. 체크포인트 커밋 제목에서 "요청: " 접두어를 뗀다(repository.ts가 PR 본문에 쓰는 것과 같은 규칙) */
async function sessionRequestTexts(session: Session): Promise<string[]> {
  const commits = await session.checkpoints.sessionCommits();
  return commits.map((commit) => commit.subject.replace(/^요청:\s*/, ''));
}

/** 세션 브랜치 지금 HEAD의 커밋 sha. 리뷰 라운드가 이번에 본 diff의 끝 지점을 기록해(ReviewRoundView.headSha)
 * 다음에 새 커밋이 쌓이면 continueReviewAfterNewCommits가 그 지점부터만 다시 보게 한다 */
async function sessionHeadSha(session: Session): Promise<string | undefined> {
  const commits = await session.checkpoints.sessionCommits();
  return commits[commits.length - 1]?.sha;
}

/**
 * 리뷰어를 부르는 방법. 도구 없이 한 번만 묻는 호출 경로가 claude-code(로컬 CLI)·api(모델 레지스트리) 두 모드에만 있어
 * (계획 호출과 같은 제약, task-plans.ts의 PLANNER_MODES) 그 밖의 백엔드에서는 undefined를 돌려준다 —
 * review-round.ts의 runReviewRounds가 이를 보고 라운드를 시작하기 전에 바로 멈춘다(stopped)
 */
function reviewAsk(session: Session, reviewerModelId?: string): ModelAsk | undefined {
  const backend = sessionBackend(session.snapshot);
  const choice = reviewerChoice(session.project, backend, reviewerModelId);
  // 설계 파이프라인(ADR-100): 사람이 리뷰마다 리뷰어 모델을 고르면(구현과 다른 계열을 고르는 용도) 세션 백엔드와 무관하게
  // 모델 레지스트리(api 호출 경로)로 그 모델을 부른다. 못 쓰면 리뷰마다 고른 것만 버리고 설정·평소 경로로 돌아간다
  if (choice?.via === 'registry' && reviewerModelId) {
    try {
      return planAskFromClient(clientForModel(modelById(reviewerModelId)));
    } catch (error) {
      console.error(`[b-studio] 리뷰어 모델 ${reviewerModelId}을 쓸 수 없어 세션의 평소 리뷰 경로로 돌아갑니다`, describe(error));
      return reviewAsk(session);
    }
  }
  if (choice?.via === 'registry') return planAskFromClient(clientForModel(modelById(choice.model)));
  if (choice?.via === 'claude-code') return claudeCodeAsk({ cwd: session.project.root, ...(choice.model ? { model: choice.model } : {}) });
  if (choice?.via === 'api-route') return planAskFromClient(clientForModel(routingDecision('AI 리뷰', 'build', session.snapshot.modelId).selected));
  return undefined;
}

/** 리뷰어를 부르는 길. registry: 모델 레지스트리 id로, claude-code: Claude Code에(model이 없으면 CLI 기본), api-route: 세션의 라우터로 */
export type ReviewerChoice = { via: 'registry'; model: string } | { via: 'claude-code'; model?: string } | { via: 'api-route' };

/**
 * AI 리뷰를 어느 모델로 부를지(#1452). 리뷰마다 고른 리뷰어(레지스트리 id) → studio.yaml의 `models.review` → `JANGSEUNG_REVIEW_MODEL`
 * → 세션의 평소 경로 순서다. 설정 값의 뜻은 계획 모델(ADR-075)과 같다 — claude-code는 Claude Code에 넘기는 모델 이름, api는 레지스트리 id.
 * 한 번만 묻는 호출 경로가 claude-code·api에만 있어(계획 호출과 같은 제약) 그 밖의 백엔드는 설정이 있어도 undefined다(지금과 같음)
 */
export function reviewerChoice(project: LoadedProject, backend: SessionMode, reviewerModelId?: string, env: Record<string, string | undefined> = process.env): ReviewerChoice | undefined {
  if (reviewerModelId) return { via: 'registry', model: reviewerModelId };
  const configured = project.spec.models?.review?.trim() || readEnv(env, 'JANGSEUNG_REVIEW_MODEL')?.trim() || undefined;
  if (backend === 'claude-code') return configured ? { via: 'claude-code', model: configured } : { via: 'claude-code' };
  if (backend === 'api') return configured ? { via: 'registry', model: configured } : { via: 'api-route' };
  return undefined;
}

/** PR에 리뷰 코멘트를 올린다. review-round.ts가 실패를 잡아 commentError로만 남기므로 여기서는 그대로 던진다 */
async function reviewPostComment(session: Session, body: string): Promise<{ url?: string }> {
  const info = await session.checkpoints.repository();
  if (!info?.pullRequestUrl) throw new Error('PR 주소가 없습니다');
  const remote = parseRemote(info.remoteUrl);
  const number = parsePullRequestNumber(info.pullRequestUrl);
  if (number === undefined) throw new Error('PR 주소에서 번호를 읽지 못했습니다');
  // GitLab은 postComment가 환경 변수 토큰을 직접 읽는다. gh CLI 대체는 GitHub·Gitea에서만 뜻이 있다(저장소 화면과 같은 경계)
  const token = remote.kind === 'github' || remote.kind === 'gitea' ? await resolveRepositoryToken(remote.kind, { allowGhCli: localFolderAllowed() }) : undefined;
  return postComment(remote, number, body, { token });
}

/**
 * diff가 가리키지만 보여주지 않는 바깥 파일을 짧게 읽어 리뷰어에게 더 준다(과제 67-a) — 리뷰어는 diff만 보고
 * SeedLoader 같은 바깥 코드가 이미 처리하는 것을 모르는 채로 같은 거짓 지적을 라운드마다 반복하던 문제를 줄인다.
 * extractDiffReferencedNames(순수 함수, diff 텍스트만 본다)가 고른 이름마다 파일명이 정확히 일치하는 파일을
 * 작업 복사본에서 찾아 앞부분만 읽는다. 못 찾거나 못 읽으면 조용히 건너뛴다(리뷰 자체를 막을 이유가 아니다)
 */
async function reviewExternalContext(session: Session, diff: string): Promise<string | undefined> {
  const names = extractDiffReferencedNames(diff);
  if (names.length === 0) return undefined;
  const diffFiles = new Set(diffFilePaths(diff));
  const walk = await walkFiles(session.project.root).catch(() => undefined);
  if (!walk) return undefined;
  const workspace = new Workspace(session.project.root);
  const excerpts: Array<{ path: string; excerpt: string }> = [];
  for (const name of names) {
    if (excerpts.length >= PR_REVIEW_EXTERNAL_CONTEXT_MAX_FILES) break;
    const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const match = walk.files.find((file) => !diffFiles.has(file) && new RegExp(`(^|/)${escaped}\\.[A-Za-z0-9]+$`).test(file));
    if (!match || excerpts.some((excerpt) => excerpt.path === match)) continue;
    try {
      const content = await workspace.read(match);
      if (content.includes('\u0000')) continue; // 바이너리는 건너뛴다
      excerpts.push({ path: match, excerpt: content.split('\n').slice(0, 60).join('\n') });
    } catch {
      // 너무 크거나 못 읽는 파일은 건너뛴다
    }
  }
  return excerpts.length > 0 ? buildPrReviewExternalContext(excerpts) : undefined;
}

/** 고침을 세션 터미널로 보낼 수 없는 까닭. 보낼 수 있으면 undefined(reviewFixBlockReason이 정한다) */
async function reviewFixBlock(session: Session): Promise<string | undefined> {
  const backend = sessionBackend(session.snapshot);
  let apiKeyReady = false;
  let apiKeyError: string | undefined;
  if (backend === 'api' && sessionTerminalAllowed()) {
    try {
      // 컨테이너 방식은 키가 아니라 서버 모델 프록시와 모델 허용 목록을 확인한다(ADR-247)
      if (sessionTerminalMode() === 'host') await selfAgentModel(session);
      else selfAgentProxyChoice(session);
      apiKeyReady = true;
    } catch (error) {
      // 키·모델을 정하지 못하면 터미널이 열리지 않는다 — 까닭을 적어 고침 실패로 닫는다(채팅식으로 돌아가지 않는다)
      apiKeyError = describe(error);
    }
  }
  return reviewFixBlockReason({ allowed: sessionTerminalAllowed(), backend, apiKeyReady, ...(apiKeyError ? { apiKeyError } : {}) });
}

/** AI 리뷰의 고침을 세션 터미널로 보내고 그 실행이 닫히기를 기다린다. 터미널로 보낼 수 없으면 채팅식으로 돌아가지 않고 까닭을 적어 고침 실패로 돌려준다 */
async function reviewRequestFix(session: Session, request: string): Promise<ReviewFixResult> {
  const id = session.snapshot.id;
  const blocked = await reviewFixBlock(session);
  if (blocked) return { ok: false, error: blocked };
  const { runReviewFixOnTerminal } = await import('./terminal-lane');
  return runReviewFixOnTerminal(id, request, { timeoutMs: REVIEW_FIX_TIMEOUT_MS, latestCheckpoint: () => session.snapshot.checkpoints[0] });
}

/**
 * PR 자동 리뷰 라운드(ADR-074)를 시작한다. exportSession이 PR을 새로 연결한 뒤 설정(auto)이 켜져 있으면 자동으로,
 * 화면의 "AI 리뷰 돌리기"·"다시 돌리기" 버튼으로 사람이 부른다. 실제 순서(리뷰 → 댓글 → 필요하면 고침 → 다음 라운드)는
 * review-round.ts의 runReviewRounds(순수 상태 기계, vitest로 따로 검증)가 정하고, 여기서는 세션의 diff·댓글·고침 요청·올리기를
 * 함수로 이어 준다. 한 번 부르면 1라운드부터 상한까지(또는 통과·오류까지) 안에서 이어간다. 절대 병합하지 않고, 강제 푸시도 하지 않는다.
 * 리뷰어 호출 토큰은 스냅샷의 review.rounds[].tokens에 남는다.
 */
export async function runReviewRound(id: string, { restart = false, reviewerModelId }: { restart?: boolean; reviewerModelId?: string } = {}): Promise<void> {
  const session = requireSession(id);
  const info = await session.checkpoints.repository();
  if (!info?.pullRequestUrl) throw new StudioError(409, 'PR을 먼저 만들어야 AI 리뷰를 돌릴 수 있습니다');
  if (session.snapshot.review?.state === 'running') throw new StudioError(409, '이미 AI 리뷰를 돌리는 중입니다');
  // 이미 끝난(통과·상한·멈춤) 리뷰가 있으면 "다시 돌리기"로만 새로 돈다(위에서 running은 이미 걸렀다). 실수로 다시 누르는 것을 막는다
  if (session.snapshot.review && !restart) {
    throw new StudioError(409, '이미 리뷰가 끝났습니다. 다시 돌리려면 "다시 돌리기"를 누르세요');
  }

  // main 따라잡기(ADR-076): 기준 브랜치가 앞서 있고 깨끗하게 병합할 수 있으면 리뷰 라운드를 돌리기 전에 조용히 먼저 따라잡는다
  await autoCatchUpBase(session);

  const cfg = session.project.spec.review;
  const requests = await sessionRequestTexts(session);
  // 요구사항 문맥은 한 번만 계산해 클로저로 넘긴다(리뷰 라운드마다 다시 계산할 필요가 없다 — 같은 세션 안에서 바뀌지 않는다)
  const requirementsContext = await reviewRequirementsContext(session, requests);
  // "다시 돌리기"로 새 리뷰를 시작하면 session.snapshot.review를 곧 rounds: []로 덮어쓴다 — 그 전에 사람이 오탐으로
  // 닫은 지적을 모아 둬야 다음 라운드의 리뷰어가 "이미 확인했다"고 알 수 있다(과제 67-b)
  const resolvedFindings = collectHumanResolvedFindings(session.snapshot.review);
  const resolvedContext = resolvedFindings.length > 0 ? buildPrReviewResolvedContext(resolvedFindings) : undefined;
  const deps: ReviewRoundDeps = {
    ask: reviewAsk(session, reviewerModelId),
    diff: () => session.checkpoints.sessionDiff(),
    requests: () => requests,
    requirementsContext: () => requirementsContext,
    externalContext: (diff) => reviewExternalContext(session, diff),
    ...(resolvedContext ? { resolvedContext: () => resolvedContext } : {}),
    // since 없이 head만 기록한다(세션 시작부터 보는 첫 리뷰라 범위를 코멘트에 적지 않는다) — 이 head가 남아야
    // 나중에 새 커밋이 쌓였을 때 continueReviewAfterNewCommits가 그 지점부터만 다시 볼 수 있다(버그 리포트 86)
    commitRange: async () => {
      const head = await sessionHeadSha(session);
      return head ? { head } : undefined;
    },
    diffSince: (sha) => session.checkpoints.diffSince(sha),
    postComment: (body) => reviewPostComment(session, body),
    requestFix: (text) => reviewRequestFix(session, text),
    push: async () => {
      await session.checkpoints.push(requireGitMemory(session));
      const repository = await describeRepository(session.checkpoints, session.sourceDirtyFiles);
      if (repository) session.snapshot.repository = repository;
    },
  };
  // 설계 파이프라인(ADR-100): 구현 모델 계열과 리뷰어 계열이 같으면 "같은 계열 검토(독립성 낮음)"로 남긴다 — 통과해도
  // 파이프라인의 "성공" 판정에는 세지 않는다(reviewIndependence). 리뷰어를 따로 고르지 않으면 이 세션의 평소 경로를
  // 그대로 쓰므로(reviewAsk) 구현과 같은 계열이다
  const implementerFamily = modelFamily(sessionBackend(session.snapshot), session.snapshot.modelId);
  // 설정으로 고정한 리뷰 모델도 실제로 부르는 모델의 계열로 센다(#1452). claude-code는 어느 모델이든 같은 계열이다
  const choice = reviewerChoice(session.project, sessionBackend(session.snapshot), reviewerModelId);
  const reviewerFamily = choice?.via === 'registry' ? modelFamily('api', choice.model) : implementerFamily;
  const independence = reviewIndependence(implementerFamily, reviewerFamily);

  session.snapshot.review = { state: 'running', maxRounds: cfg.maxRounds, rounds: [], ...(reviewerModelId ? { reviewerModelId } : {}), independence };
  void runReviewRounds(deps, cfg.maxRounds, (state) => {
    session.snapshot.review = { ...state, ...(reviewerModelId ? { reviewerModelId } : {}), independence };
    emit(session, { type: 'review_round', review: session.snapshot.review });
  }).catch((error: unknown) => {
    session.snapshot.review = { state: 'stopped', maxRounds: cfg.maxRounds, rounds: session.snapshot.review?.rounds ?? [], ...(reviewerModelId ? { reviewerModelId } : {}), independence };
    emit(session, { type: 'review_round', review: session.snapshot.review });
    console.error('[b-studio] AI 리뷰 라운드가 예기치 않게 실패했습니다', describe(error));
  });
}

/**
 * 이미 열려 있던 PR에 이번 export로 새 커밋이 쌓였고 AI 리뷰 자동(auto)이 켜져 있을 때, 마지막으로 리뷰한
 * 커밋(review.rounds의 가장 최근 라운드의 headSha) 이후의 diff만으로 리뷰를 이어 돈다(버그 리포트 86: PR을
 * 다시 만들 때 리뷰가 다시 돌지 않아 새 코드 123줄이 리뷰 없이 들어갔다). exportSession이 PR을 "새로" 연결한
 * 경우(runReviewRound가 처음부터 돈다)와 달리, 여기는 처음부터 다시 돌지 않고 review-round.ts의 runReviewRounds에
 * resume으로 기존 rounds를 넘겨 라운드 번호를 이어간다 — 라운드 상한(maxRounds)도 이 PR이 지금까지 돈 리뷰
 * 호출 전체에 걸친 값이라, 이미 상한에 닿아 있으면 runReviewRounds가 새로 리뷰를 부르지 않고 그 사실만 남긴다.
 *
 * 다음 중 하나라도 해당하면 아무것도 하지 않는다(모두 "돌 일이 없다"는 뜻이지 실패가 아니다):
 *  - 리뷰를 한 번도 돌린 적이 없다(review 없음) — 이 PR은 애초에 AI 리뷰를 쓴 적이 없다
 *  - 지금 리뷰가 도는 중이다 — 겹쳐 돌지 않는다
 *  - 마지막 라운드가 headSha를 남기지 않았다(이 기능이 생기기 전에 끝난 리뷰) — 범위를 모르니 섣불리 전체를
 *    다시 보지 않는다(사람이 "다시 돌리기"로 명시적으로 새로 시작할 수 있다)
 *  - 마지막으로 리뷰한 커밋과 지금 HEAD가 같다 — 새 커밋이 없다
 */
export async function continueReviewAfterNewCommits(id: string): Promise<void> {
  const session = requireSession(id);
  const review = session.snapshot.review;
  if (!review || review.state === 'running') return;
  const info = await session.checkpoints.repository();
  if (!info?.pullRequestUrl) return;

  const lastRound = review.rounds[review.rounds.length - 1];
  if (!lastRound) return;
  // headSha가 없는 라운드는 이 기록이 생기기 전에 끝난 리뷰다. 그 라운드가 시작될 때의 HEAD(그 전에 만든 마지막 커밋)를
  // 기준점으로 삼는다. 커밋 시각은 초 단위라 라운드 시작과 같은 초에 만든 커밋은 그 라운드가 본 것으로 친다(리뷰 뒤
  // 고침 커밋은 보통 분 단위로 늦게 생긴다). 그래도 못 정하면 조용히 넘어가지 않고 대화에 알린다(도그푸딩 마찰 87)
  const sinceSha = lastRound.headSha ?? (await session.checkpoints.commitBefore(lastRound.startedAt));
  if (!sinceSha) {
    emit(session, { type: 'notice', text: `PR에 새 커밋을 올렸지만 이전 리뷰 라운드 ${lastRound.round}가 어느 커밋까지 봤는지 알 수 없어 AI 리뷰를 이어 돌리지 않았습니다. 리뷰를 다시 돌리려면 PR 리뷰의 다시 돌리기를 누르세요`, at: new Date().toISOString() });
    return;
  }
  const headSha = await sessionHeadSha(session);
  if (!headSha || sinceSha === headSha) return;

  // main 따라잡기(ADR-076): 리뷰를 이어 돌리기 전에 조용히 먼저 따라잡는다(runReviewRound와 같은 이유)
  await autoCatchUpBase(session);

  const cfg = session.project.spec.review;
  const requests = await sessionRequestTexts(session);
  const requirementsContext = await reviewRequirementsContext(session, requests);
  const resolvedFindings = collectHumanResolvedFindings(review);
  const resolvedContext = resolvedFindings.length > 0 ? buildPrReviewResolvedContext(resolvedFindings) : undefined;
  const deps: ReviewRoundDeps = {
    ask: reviewAsk(session, review.reviewerModelId),
    // 세션 시작부터가 아니라 마지막으로 리뷰한 커밋부터 지금 HEAD까지만 본다 — 이미 통과한 변경을 다시 지적하지 않는다.
    // 라운드 안에서 고침 커밋이 쌓여도 since는 그대로라 다음 라운드는 그 고침까지 포함한 diff를 본다(처음 리뷰가
    // 매 라운드 base...head 전체를 다시 보는 것과 같은 모양, 기준점만 세션 시작이 아니라 sinceSha다)
    diff: () => session.checkpoints.diffSince(sinceSha),
    requests: () => requests,
    requirementsContext: () => requirementsContext,
    externalContext: (diff) => reviewExternalContext(session, diff),
    ...(resolvedContext ? { resolvedContext: () => resolvedContext } : {}),
    commitRange: async () => {
      const head = await sessionHeadSha(session);
      return head ? { since: sinceSha, head } : undefined;
    },
    diffSince: (sha) => session.checkpoints.diffSince(sha),
    postComment: (body) => reviewPostComment(session, body),
    requestFix: (text) => reviewRequestFix(session, text),
    push: async () => {
      await session.checkpoints.push(requireGitMemory(session));
      const repository = await describeRepository(session.checkpoints, session.sourceDirtyFiles);
      if (repository) session.snapshot.repository = repository;
    },
  };
  const independence = review.independence ?? 'unknown';
  const reviewerModelId = review.reviewerModelId;

  session.snapshot.review = { ...review, state: 'running' };
  emit(session, { type: 'review_round', review: session.snapshot.review });
  void runReviewRounds(
    deps,
    cfg.maxRounds,
    (state) => {
      session.snapshot.review = { ...state, ...(reviewerModelId ? { reviewerModelId } : {}), independence };
      emit(session, { type: 'review_round', review: session.snapshot.review });
    },
    { rounds: review.rounds },
  ).catch((error: unknown) => {
    session.snapshot.review = { state: 'stopped', maxRounds: cfg.maxRounds, rounds: review.rounds, ...(reviewerModelId ? { reviewerModelId } : {}), independence };
    emit(session, { type: 'review_round', review: session.snapshot.review });
    console.error('[b-studio] 새 커밋에 대한 AI 리뷰 이어가기 라운드가 예기치 않게 실패했습니다', describe(error));
  });
}

/**
 * 사람이 리뷰 라운드의 지적 하나를 오탐으로 닫는다(과제 67-b) — 리뷰어는 diff만 보고 실제 PostgreSQL 시퀀스가
 * 이미 복원됐다는 증거를 볼 수 없어 같은 거짓 지적을 라운드마다 되풀이할 수 있다. 사람이 직접 확인한 이유를 남기면
 * (1) 그 라운드가 막는 지적을 모두 사람이 확인했을 때 "라운드 상한"처럼 사람을 기다리던 상태를 "사람이 확인함"으로
 * 바꾸고, (2) 다음 라운드의 리뷰어 문맥에 "이미 확인했다"고 전해 되풀이를 막는다(runReviewRound의 resolvedContext).
 * 원래 그 라운드가 PR에 댓글을 남겼으면(commentUrl) 같은 댓글 API로 이유를 답글처럼 남긴다 — 실패해도 결정 자체는 막지 않는다
 */
export async function resolveReviewFinding(
  id: string,
  { round: roundNumber, findingIndex, reason, by }: { round: number; findingIndex: number; reason: string; by?: string },
): Promise<SessionSnapshot> {
  const session = requireSession(id);
  const review = session.snapshot.review;
  if (!review) throw new StudioError(409, 'AI 리뷰를 아직 돌리지 않았습니다');
  const round = review.rounds.find((candidate) => candidate.round === roundNumber);
  if (!round) throw new StudioError(404, `${roundNumber}라운드를 찾을 수 없습니다`);
  const finding = round.findings?.[findingIndex];
  if (!finding) throw new StudioError(404, '지적을 찾을 수 없습니다');
  const trimmedReason = reason.trim();
  if (!trimmedReason) throw new StudioError(400, '오탐으로 닫는 이유를 입력하세요');

  const humanResolutions = { ...round.humanResolutions, [findingIndex]: { reason: trimmedReason, by, at: new Date().toISOString() } };
  const blockingIndexes = (round.findings ?? []).reduce<number[]>((acc, candidate, index) => (isBlockingFinding(candidate) ? [...acc, index] : acc), []);
  const allBlockingResolved = blockingIndexes.length > 0 && blockingIndexes.every((index) => humanResolutions[index] !== undefined);
  const updatedRound: ReviewRoundView = { ...round, humanResolutions, status: allBlockingResolved ? 'resolved_by_human' : round.status };
  const rounds = review.rounds.map((candidate) => (candidate.round === roundNumber ? updatedRound : candidate));
  const state: ReviewStateView['state'] = allBlockingResolved && (review.state === 'capped' || review.state === 'stopped') ? 'resolved' : review.state;
  session.snapshot.review = { ...review, rounds, state };
  emit(session, { type: 'review_round', review: session.snapshot.review });

  if (round.commentUrl) {
    try {
      await reviewPostComment(session, buildReviewResolutionComment(finding, trimmedReason));
    } catch (error) {
      // 댓글 실패는 결정 자체를 막지 않는다(라운드 코멘트와 같은 규칙, review-round.ts의 commentError)
      console.error('[b-studio] 리뷰 지적 해소 댓글을 남기지 못했습니다', describe(error));
    }
  }
  return session.snapshot;
}

/**
 * 기준 브랜치(main 등)가 이 세션보다 얼마나 앞서 있는지 확인한다(ADR-076). 원격 연동이 없는 세션은 확인할 것이 없다.
 * 화면(repository-bar)이 가볍게(예: 60초마다) 물어 "N커밋 앞서 있습니다 · 따라잡기"를 보여 준다
 */
export async function baseStatus(id: string, options: { force?: boolean } = {}): Promise<BaseStatus> {
  const session = requireSession(id);
  if (!session.snapshot.repository) throw new StudioError(409, '원본 프로젝트가 Git 저장소가 아니어서 확인할 기준 브랜치가 없습니다');
  const remembered = session.git;
  // 확인하지 못했으면 통과로 두지 않는다(이슈 #699)
  if (!remembered) throw new StudioError(409, '작업 복사본의 Git 상태를 기억하지 못해 기준 브랜치를 확인하지 못했습니다. 작업 복사본의 git 저장소를 확인한 뒤 다시 시도하세요');
  // baseStatus는 새로 가져올 때 원격에 닿는다. 그 전에 기억한 Git과 견주는 확인을 지난다(#remoteGit) — 실패는 409로 알린다
  return session.checkpoints.baseStatus(remembered, options).catch((error: unknown) => {
    throw new StudioError(409, describe(error));
  });
}

/**
 * 다시 검증(#798, ADR-181). 에이전트 실행 없이 지금 체크포인트의 내용을 같은 게이트로 처음부터 돌린다: 관리 서비스를 모두
 * 다시 띄우고, 계약과 선언한 확인(테스트·화면 확인 등)을 모두 돈다. 쓰임은 기준 브랜치를 따라잡은 뒤, 선언한 테스트를 바꾼 뒤다.
 *  - 지금(head) 체크포인트만 확인한다. 작업 복사본이 그 체크포인트와 다르면(체크포인트에 없는 변경) 돌리지 않는다.
 *    게이트는 디스크에 있는 것을 확인하므로, 다르면 확인한 내용과 기록에 적을 체크포인트가 달라진다
 *  - 돌리는 동안 작업 복사본이나 head가 바뀌면 통과로 남기지 않는다(앞뒤 지문 대조)
 *  - 결과는 세션 기록(이벤트와 snapshot.reverifications)에만 남긴다. 새 체크포인트·트레일러를 만들지 않는다
 * 검사는 오래 걸리므로 막는 조건만 확인하고 돌아간다. 결과는 reverify_finished 이벤트로 알린다
 */
export async function reverifySession(id: string, by: string, sha?: string): Promise<{ sha: string }> {
  const session = requireSession(id);
  session.life.claims.checkTask('reverify');
  const head = session.snapshot.checkpoints[0];
  if (!head) throw new StudioError(409, '다시 검증할 체크포인트가 없습니다');
  if (sha !== undefined && sha !== head.sha) throw new StudioError(409, '지금 체크포인트만 다시 검증할 수 있습니다. 앞 체크포인트를 확인하려면 먼저 그 시점으로 되돌리세요');

  // 확인을 마칠 때까지 다른 요청이 끼어들지 못하게 먼저 잡는다
  const ticket = session.life.claims.beginTask('reverify');
  mirrorBusy(session);
  let before: { head: string; pending: string };
  try {
    await session.relaying;
    before = await reverifyState(session);
    if (before.head !== head.sha) throw new StudioError(409, '체크포인트 기록이 바뀌었습니다. 화면을 새로 고친 뒤 다시 검증하세요');
    if (before.pending !== '') throw new StudioError(409, '작업 복사본에 체크포인트에 없는 변경이 있어 다시 검증하지 않습니다. 변경을 요청으로 보내 체크포인트로 남기거나 되돌린 뒤 다시 검증하세요');
  } catch (error) {
    releaseTicket(session, ticket);
    throw error;
  }

  const startedAt = new Date().toISOString();
  emit(session, { type: 'reverify_started', sha: head.sha, shortSha: head.shortSha, by, at: startedAt });
  void (async () => {
    let record: ReverifyRecord;
    try {
      const outcome = await runReverify(session, before);
      record = { sha: head.sha, shortSha: head.shortSha, by, startedAt, finishedAt: new Date().toISOString(), ...outcome };
      session.snapshot.reverifications = [record, ...(session.snapshot.reverifications ?? [])].slice(0, REVERIFY_LIMIT);
    } finally {
      // 새로 연결한 브라우저가 실행 중 상태에 멈추지 않도록 이벤트보다 먼저 푼다(이 작업의 표로만 푼다)
      releaseTicket(session, ticket);
    }
    if (!session.stop.signal.aborted) emit(session, { type: 'reverify_finished', record });
  })();
  return { sha: head.sha };
}

/** 다시 검증의 앞뒤 대조값: head 커밋과, 체크포인트 이후 바뀐 파일(추적 밖 생성물 포함)의 지문. 바뀐 것이 없으면 pending은 빈 글이다 */
async function reverifyState(session: Session): Promise<{ head: string; pending: string }> {
  // list(n)은 세션 시작 체크포인트를 늘 끝에 붙이므로, 1을 주면 시작 체크포인트만 온다. 2를 줘야 맨 앞이 head다
  const [latest] = await session.checkpoints.list(2);
  return { head: latest?.sha ?? '', pending: await session.checkpoints.pendingFingerprint() };
}

type ReverifyOutcome = Pick<ReverifyRecord, 'ok' | 'summary' | 'passedStages' | 'failed' | 'platformFailure'>;

async function runReverify(session: Session, before: { head: string; pending: string }): Promise<ReverifyOutcome> {
  const signal = session.stop.signal;
  const unfinished = (summary: string): ReverifyOutcome => ({ ok: false, summary, passedStages: [], failed: [] });
  let gate: VerificationGate;
  let outcome: Awaited<ReturnType<VerificationGate['check']>>;
  try {
    await ensureBooted(session);
    const infra = await ensureReadySessionInfra(session, signal);
    if (!infra.ok) return unfinished(`검증을 시작하지 못했습니다: ${infra.reason}`);
    // 평가 자산의 복사본을 지금 체크포인트의 판으로 맞춘다(#745). 에이전트 실행의 게이트와 같은 준비다
    await syncEvaluationAssetsFromCheckpoint(session);
    const requirementsBaseline = (await session.checkpoints.fileAt(REQUIREMENTS_FILE, before.head)) ?? null;
    const workspace = new Workspace(session.project.root);
    workspace.beginRun(requirementsBaseline);
    gate = await VerificationGate.create({
      project: session.project,
      sandbox: session.sandbox,
      secretFinder: () => gateFindSecrets(session),
      workspace,
      allowBreaking: false,
      // 다시 검증은 고칠 사람이 없다. 한 번 돌고 결과를 남긴다
      maxVerifyAttempts: 1,
      recheck: true,
      fetcher: fetchContract,
      signal,
      onServiceStatus: (event) => onServiceStatus(session, event),
      onEvent: () => {},
    });
    outcome = await gate.check();
  } catch (error) {
    return unfinished(`검증을 끝내지 못했습니다: ${describe(error)}`);
  }

  const failed = gate.checks.filter((check) => !check.ok).map((check) => ({ name: check.name, ...(check.detail ? { detail: check.detail.split('\n')[0] } : {}) }));
  for (const service of gate.report?.restarted ?? []) {
    if (!service.ready) failed.push({ name: service.service, ...(service.error ? { detail: service.error.split('\n')[0] } : {}) });
  }
  const passedStages = [...gate.passedStages];
  if (gate.platformFailure) return { ok: false, summary: `jangseung 쪽(샌드박스·도커) 문제로 검증을 끝내지 못했습니다: ${gate.platformFailure}`, passedStages, failed, platformFailure: gate.platformFailure };

  // 검사가 디스크에서 본 내용이 기록할 체크포인트와 같았는지 끝에서 다시 본다. 다르면 무엇을 확인했는지 말할 수 없다
  const after = await reverifyState(session).catch(() => undefined);
  if (!after || after.head !== before.head || after.pending !== before.pending) {
    return { ok: false, summary: '검사하는 동안 작업 복사본이나 체크포인트가 바뀌어 결과를 통과로 남기지 않았습니다. 다시 검증하세요', passedStages, failed };
  }
  if (outcome.kind === 'pass') return { ok: true, summary: `같은 게이트를 다시 통과했습니다(${passedStages.join(', ') || '통과한 단계 없음'})`, passedStages, failed };
  const reason = outcome.kind === 'exhausted' ? outcome.summary : '검증 게이트를 통과하지 못했습니다';
  return { ok: false, summary: failed.length > 0 ? `${reason}: ${failed.map((check) => check.name).join(', ')}` : reason, passedStages, failed };
}

async function runBaseCatchUp(session: Session): Promise<StudioEvent> {
  const start: StartOptions = { signal: session.stop.signal, onStatus: (status) => onServiceStatus(session, status) };
  let baselines: Awaited<ReturnType<typeof captureBaselines>>;
  let result: RemoteSyncResult;
  try {
    // 계약 비교 기준은 병합한 변경이 반영되기 전에 잡는다
    baselines = await captureBaselines(session.sandbox, session.project);
    result = await session.checkpoints.integrateBase(requireGitMemory(session));
  } catch (error) {
    return { type: 'base_sync_failed', error: describe(error), conflicts: error instanceof RemoteConflictError ? error.conflicts : undefined };
  }

  if (result.status === 'up-to-date') {
    const repository = (await describeRepository(session.checkpoints, session.sourceDirtyFiles))!;
    session.snapshot.repository = repository;
    return { type: 'base_synced', status: 'up-to-date', commits: 0, files: [], checkpoints: session.snapshot.checkpoints, repository };
  }

  let report: VerificationReport | undefined;
  try {
    // 기준 브랜치가 의도한 API 변경은 막지 않고 결과로 보여 준다(리뷰어 커밋 가져오기와 같은 이유). 기동 실패와 시크릿 값은 막는다
    report = await verifyChanges({ sandbox: session.sandbox, project: session.project, changedFiles: result.files, baselines, allowBreaking: true, start, findSecrets: await gateFindSecrets(session) });
    if (!report.ok) return await undoBaseSync(session, result, report, '따라잡은 변경이 검증 게이트를 통과하지 못해 따라잡기 전 체크포인트로 되돌렸습니다', start);

    const checkpoint = result.checkpoint!;
    await saveDatabases(session, checkpoint.sha);
    session.snapshot.checkpoints = await session.checkpoints.list();
    await rememberGit(session);
    let repository = (await describeRepository(session.checkpoints, session.sourceDirtyFiles))!;
    // PR이 이미 있는 세션은 뒤처진 채 두지 않고 바로 밀어 둔다(다음 리뷰·머지가 최신 기준으로 돈다). PR을 새로 만들지는 않는다
    if (repository.pullRequestUrl) {
      await session.checkpoints.push(requireGitMemory(session));
      repository = (await describeRepository(session.checkpoints, session.sourceDirtyFiles))!;
    }
    session.snapshot.repository = repository;
    return {
      type: 'base_synced',
      status: 'merged',
      commits: result.commits.length,
      files: result.files,
      checkpoint,
      report,
      checkpoints: session.snapshot.checkpoints,
      repository,
    };
  } catch (error) {
    return undoBaseSync(session, result, report, `따라잡은 변경을 확인하지 못해 따라잡기 전 체크포인트로 되돌렸습니다: ${describe(error)}`, start);
  }
}

/** 검증된 체크포인트만 남긴다. 파일과 데이터베이스를 병합 전으로 되돌리고 바뀐 서비스를 다시 띄운다 */
async function undoBaseSync(
  session: Session,
  result: RemoteSyncResult,
  report: VerificationReport | undefined,
  error: string,
  start: StartOptions,
): Promise<StudioEvent> {
  try {
    // 되돌리기 전에 아직 체크포인트로 남기지 않은 변경이 있었으면 버리기 전에 백업한다(ADR-099)
    const { files, backup } = await session.checkpoints.restore(result.previous);
    if (files.includes(SPEC_FILE)) await reloadSessionProject(session);
    const database = await session.databases.restore(result.previous, session.stop.signal);
    const restart = await restartServicesFor(session.sandbox, session.project, files, start, { alsoRestart: database.dependents });
    session.snapshot.checkpoints = await session.checkpoints.list();
    await rememberGit(session);
    return {
      type: 'base_sync_failed',
      error,
      files: result.files,
      report,
      restarted: restart.restarted,
      checkpoints: session.snapshot.checkpoints,
      backup,
    };
  } catch (undoError) {
    return { type: 'base_sync_failed', error: `${error}. 되돌리지도 못했습니다: ${describe(undoError)}`, files: result.files, report };
  }
}

/**
 * repository.autoCatchUp(기본 켬)이 켜져 있고 기준 브랜치가 앞서 있으면, AI 리뷰 라운드를 돌리거나 올리기 전에
 * 조용히 먼저 따라잡는다(ADR-076). 충돌하면(사람이 따로 처리해야 하면) 건드리지 않고 그대로 진행한다 —
 * 리뷰나 올리기 자체를 막지 않는다. 이미 다른 작업이 진행 중이면(드문 경쟁) 이번에는 건너뛴다
 */
async function autoCatchUpBase(session: Session): Promise<void> {
  if (!session.snapshot.repository) return;
  if (session.project.spec.repository?.autoCatchUp === false) return;
  // 바쁘거나 멈추는 중이면 건너뛴다. **기다리기(`await`) 전에** 점유를 잡는다: 옛 코드는 확인한 뒤 기다리고 나서 잡아, 그 사이에 시작한 요청의 `running`을 끝에서 풀었다
  const ticket = session.life.claims.beginCatchUp();
  if (ticket === undefined) return;
  mirrorBusy(session);
  try {
    const remembered = session.git;
    // 확인하지 못했으면 따라잡지 않는다. 올리기·리뷰의 가드가 이 상태를 통과로 두지 않고 멈춘다(이슈 #699)
    if (!remembered) return;

    const status = await session.checkpoints.baseStatus(remembered).catch(() => undefined);
    if (!status || status.behind === 0) return;

    emit(session, { type: 'base_sync_started' });
    const event = await runBaseCatchUp(session);
    releaseTicket(session, ticket);
    emit(session, event);
  } finally {
    releaseTicket(session, ticket);
  }
}

async function describeRepository(store: CheckpointStore, sourceDirtyFiles: number): Promise<RepositoryView | undefined> {
  const info = await store.repository();
  if (!info) return undefined;
  const remote = parseRemote(info.remoteUrl);
  // 이슈 발행(requirementIssuesContext)과 같은 토큰 찾기를 쓴다(ADR-107) — gh CLI 로그인만으로도 "올리고 PR 만들기"가 보여야 한다
  const token = await repositoryPullRequestToken(remote);
  return {
    remote: remote.display,
    kind: remote.kind,
    base: info.base,
    branch: info.branch,
    subdir: info.subdir,
    sourceDirtyFiles,
    pushedSha: info.pushedSha,
    pullRequestUrl: info.pullRequestUrl,
    // 기준 브랜치가 원격에 없으면 마지막으로 확인한 PR 대상(원격의 기본 브랜치)으로 작성 페이지 주소를 만든다
    compareUrl: compareUrl(remote, info.pullRequestBase ?? info.base, info.branch),
    canCreatePullRequest: canCreatePullRequest(remote, process.env, token),
  };
}

/** PR 생성에 쓸 토큰(개인 PC 모드면 gh CLI 로그인 대체까지). GitLab 등 gh CLI 대체가 뜻 없는 호스트는 undefined(canCreatePullRequest·createPullRequest가 환경 변수만 본다) */
async function repositoryPullRequestToken(remote: RemoteLocation): Promise<string | undefined> {
  if (remote.kind !== 'github' && remote.kind !== 'gitea') return undefined;
  return cachedRepositoryToken(remote.kind, { allowGhCli: localFolderAllowed() });
}

/** 사내 저장소가 커밋 작성자를 검사하면 체크포인트 작성자를 실제 계정으로 바꿔야 한다 */
function gitAuthor(): GitAuthor | undefined {
  const name = readEnv(process.env, 'JANGSEUNG_GIT_AUTHOR_NAME')?.trim();
  const email = readEnv(process.env, 'JANGSEUNG_GIT_AUTHOR_EMAIL')?.trim();
  return name && email ? { name, email } : undefined;
}

/** 지금 변경 화면(#924)이 한 번에 받는 파일 수와 diff 글자 수. 새 파일 하나는 이만큼만 읽는다 */
const LIVE_CHANGES_MAX_FILES = 300;
const LIVE_CHANGES_MAX_CHARS = 600_000;
const LIVE_NEW_FILE_BYTES = 96 * 1024;

/** diff에서 더한 줄과 뺀 줄 수(머리 줄 +++·--- 는 세지 않는다) */
function countPatchLines(patch: string): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const line of patch.split('\n')) {
    if (line.startsWith('+++') || line.startsWith('---')) continue;
    if (line.startsWith('+')) added++;
    else if (line.startsWith('-')) removed++;
  }
  return { added, removed };
}

/** 아직 기록에 없는 새 파일을 빈 파일 대비 diff로 만든다. 링크는 따라가지 않고, 앞부분만 읽는다 */
async function newFilePatch(root: string, file: string, redact: (text: string) => string): Promise<Pick<LiveChangeFile, 'patch' | 'binary' | 'unsupported' | 'truncated'>> {
  const absolute = path.join(root, file);
  const info = await lstat(absolute).catch(() => undefined);
  if (!info || !info.isFile()) return { unsupported: true };
  const handle = await open(absolute, 'r');
  let buffer: Buffer;
  try {
    const chunk = Buffer.alloc(Math.min(info.size, LIVE_NEW_FILE_BYTES));
    const { bytesRead } = await handle.read(chunk, 0, chunk.length, 0);
    buffer = chunk.subarray(0, bytesRead);
  } finally {
    await handle.close();
  }
  if (buffer.subarray(0, 8_000).includes(0)) return { binary: true };
  const cut = info.size > buffer.length;
  // 자른 끝의 깨진 글자와 반쪽 줄은 버린다
  let text = buffer.toString('utf8');
  if (cut) text = text.slice(0, Math.max(0, text.lastIndexOf('\n') + 1));
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  const body = lines.map((line) => `+${line}`).join('\n');
  const patch = redact(`--- /dev/null\n+++ b/${file}\n@@ -0,0 +1,${lines.length} @@\n${body}${body ? '\n' : ''}`);
  return { patch, ...(cut ? { truncated: true } : {}) };
}

/**
 * 마지막 체크포인트 이후의 지금 변경(#924): desk가 체크포인트 전에 에이전트가 무엇을 바꾸는지 보고 줄마다 의견을 단다.
 * 코드 화면처럼 생성물·비밀 파일은 빼고 시크릿 값을 가린다. 새 파일은 빈 파일 대비 diff로, 바이너리는 내용 없이 표시만 한다.
 * 원격 저장소가 있으면 기준 브랜치와 갈라진 정도를 함께 준다(확인하지 못하면 뺀다 — 화면은 변경을 먼저 보인다)
 */
export async function liveChanges(id: string): Promise<LiveChanges> {
  const session = requireSession(id);
  // 작업 복사본에 새로 선언한 시크릿도 가린다(#1879)
  await refreshSessionSecretsIfSpecChanged(session);
  const redact = (text: string) => session.sandbox.redact(text);
  const pending = (await session.checkpoints.pendingChanges()).filter((change) => !isDeniedPath(change.file));
  const files: LiveChangeFile[] = [];
  let chars = 0;
  let truncated = pending.length > LIVE_CHANGES_MAX_FILES;
  for (const change of pending.slice(0, LIVE_CHANGES_MAX_FILES)) {
    if (chars >= LIVE_CHANGES_MAX_CHARS) {
      truncated = true;
      files.push({ ...change, added: 0, removed: 0, truncated: true });
      continue;
    }
    const shown: Pick<LiveChangeFile, 'patch' | 'binary' | 'unsupported' | 'truncated'> =
      change.change === 'added'
        ? await newFilePatch(session.project.root, change.file, redact).catch(() => ({ unsupported: true as const }))
        : await session.checkpoints.pendingPatch(change.file, redact).then((patch) => (/^Binary files /m.test(patch) ? { binary: true as const } : { patch, ...(patch.includes('[... 길어서') ? { truncated: true as const } : {}) }));
    chars += shown.patch?.length ?? 0;
    files.push({ ...change, ...shown, ...countPatchLines(shown.patch ?? '') });
  }
  // list(n)은 최근 n-1개와 세션 시작을 준다. list(1)은 늘 시작이라 마지막 체크포인트가 아니었다(#955)
  const head = (await session.checkpoints.list(2).catch(() => []))[0]?.shortSha;
  const repository = session.snapshot.repository;
  let base: Partial<Pick<LiveChanges, 'base' | 'behind' | 'ahead'>> = {};
  if (repository && session.git) {
    const status = await session.checkpoints.baseStatus(session.git).catch(() => undefined);
    if (status) base = { base: status.base, behind: status.behind, ...(status.aheadCommits !== undefined ? { ahead: status.aheadCommits } : {}) };
  }
  return { files, truncated, ...(head ? { head } : {}), ...(repository ? { branch: repository.branch } : {}), ...base };
}

export async function checkpointPatch(id: string, sha: string): Promise<string> {
  const session = requireSession(id);
  if (!session.snapshot.checkpoints.some((checkpoint) => checkpoint.sha === sha)) {
    throw new StudioError(404, '체크포인트를 찾을 수 없습니다');
  }
  // 코드 탭의 diff처럼 시크릿 값을 가린다(#751). 세션 중에 새로 선언한 시크릿도 가린다(#1879)
  await refreshSessionSecretsIfSpecChanged(session);
  return session.checkpoints.patch(sha, (text) => session.sandbox.redact(text));
}

/**
 * 체크포인트 하나의 근거(#1983): 그 체크포인트를 남긴 검증의 기록을 정리한다. 멈춘 세션도 남은 기록에서 읽는다
 * (그때는 샌드박스가 없어 시크릿 값은 기록할 때 가린 그대로다).
 */
export async function checkpointEvidence(id: string, sha: string): Promise<CheckpointEvidence> {
  await recoverSessions();
  const live = store.sessions.get(id);
  const entry: Session | ArchivedSession | undefined = live ?? archived.get(id);
  if (!entry) throw new StudioError(404, '세션을 찾을 수 없습니다');
  const checkpoint = entry.snapshot.checkpoints.find((candidate) => candidate.sha === sha);
  if (!checkpoint) throw new StudioError(404, '체크포인트를 찾을 수 없습니다');
  // 세션 중에 새로 선언한 시크릿도 가린다(#1879)
  if (live) await refreshSessionSecretsIfSpecChanged(live);
  const redact = live ? (text: string) => live.sandbox.redact(text) : (text: string) => text;
  return buildCheckpointEvidence(checkpoint, entry.record.history(), evidenceCleaner(redact, evidencePlaces(entry.snapshot)));
}

// ---------------------------------------------------------------------------
// 명세 → 요구사항 → 검증 추적(ADR-079). "명세" 탭이 쓴다.
// ---------------------------------------------------------------------------

/** docs/requirements.md를 다시 읽을 때, 화면이 요구사항마다 보여 줄 근거·상태·확신 표시·대화창 채우기 글을 합친 모양 */
export interface RequirementView extends Requirement {
  status: RequirementStatus;
  confidence: '🟢' | '🟡' | '🔴';
  evidence: RequirementEvidence;
  /** "이 요구사항 작업" 버튼이 채운다(서버가 만든 글을 그대로 쓴다 — 화면은 조립하지 않는다). 발행된 이슈가 있으면 번호를 함께 안내한다(ADR-092) */
  workPrefill: string;
  /** 이슈로 발행했을 때 생긴 하위 이슈 번호. 발행하지 않았으면 없다 */
  issue?: number;
  /** "검증됨"을 만든 증거의 종류(ADR-103). 검증됨이 아니면 'none' */
  verifiedBy: 'test' | 'docs' | 'manual' | 'none';
  /** 요구사항 스멜 린트 결과(고칠 것과 권고). 화면이 카드에 그대로 보인다(#819) */
  lint: RequirementLintWarning[];
  /** 고칠 것(mustFix)이 하나도 없으면 true */
  ready: boolean;
}

export interface RequirementsSnapshot {
  /** docs/requirements.md가 세션 작업 복사본에 있는지. 없으면 requirements는 항상 빈 배열이다 */
  exists: boolean;
  requirements: RequirementView[];
  /** 필수(must) 요구사항이 있고 모두 고칠 것 없이 적혔으면 true. 요구사항이 없으면 없다 */
  ready?: boolean;
  coverage?: RequirementCoverage;
  /** "전체 계획 세우기" 버튼이 채운다. must 요구사항이 하나도 없으면 없다 */
  allMustHavesPrefill?: string;
  /** "## 가정" 절(데이터 규모·동시성/트래픽·성능 관련 제약). docs/requirements.md가 없거나 절이 없으면 빈 배열 */
  assumptions: string[];
  /** "## 사람이 할 일" 절(저장소 권한·협업자 추가, 이메일 제출 등) — 요구사항이 아니다, 에이전트가 절대 하지 않는다 */
  manualSteps: string[];
  /** 검증 상태가 어느 체크포인트 기준인지. 에이전트 실행 중이면 진행 중인 변경은 아직 반영되지 않았다 */
  evidenceBasis?: RequirementEvidenceBasis;
  /**
   * 마지막 추출 결과가 세션 상태 폴더에 남아 있으면 있다(버그 리포트 A, ADR-097 개정). "추출 결과" 하위 화면이
   * 배너 없이 항상 그대로 보여준다 — 페이지를 새로고침하거나 "뽑는 중"에 개발 서버가 재시작돼도, docs/requirements.md로
   * 저장(apply)한 뒤에도 "지우기"를 직접 누르기 전까지 잃지 않는다.
   */
  draft?: PersistedRequirementsExtractionDraft;
}

const TEST_SCAN_IGNORED_DIRS = new Set(['node_modules', '.git', '.next', 'dist', 'build', 'out', '.gradle', '.venv', '__pycache__', 'coverage', 'design']);
/** 테스트 파일 스캔이 너무 오래 걸리지 않게 두는 안전판(대부분의 과제 저장소는 이 안에 다 들어온다) */
const TEST_SCAN_MAX_FILES = 400;
const TEST_SCAN_MAX_FILE_BYTES = 200_000;

/**
 * 세션 작업 복사본에서 테스트로 보이는 파일을 찾아 읽는다(JUnit *.Test.java, Jest/Vitest/Playwright *.test.ts 등).
 * node_modules·생성물 폴더는 건너뛰고, 파일 수·크기에 안전판을 둔다 — 요구사항 탭을 열 때마다 도는 동기 스캔이라
 * 과제 저장소 크기를 벗어나면 값싸게 멈춰야 한다.
 */
async function scanWorkingCopyTestFiles(root: string): Promise<ScannedFile[]> {
  const files: ScannedFile[] = [];
  async function walk(dir: string): Promise<void> {
    if (files.length >= TEST_SCAN_MAX_FILES) return;
    let entries: import('node:fs').Dirent[];
    try {
      entries = await readdir(dir, { withFileTypes: true, encoding: 'utf8' });
    } catch {
      return; // 권한 없음 등은 조용히 건너뛴다 — 증거 하나 놓치는 것이 탭 전체를 실패시키는 것보다 낫다
    }
    for (const entry of entries) {
      if (files.length >= TEST_SCAN_MAX_FILES) return;
      if (entry.isDirectory()) {
        if (entry.name.startsWith('.') || TEST_SCAN_IGNORED_DIRS.has(entry.name)) continue;
        await walk(path.join(dir, entry.name));
      } else if (entry.isFile() && isLikelyTestFile(entry.name)) {
        const absolute = path.join(dir, entry.name);
        try {
          const stats = await stat(absolute);
          if (stats.size > TEST_SCAN_MAX_FILE_BYTES) continue;
          const content = await readFile(absolute, 'utf8');
          files.push({ path: path.relative(root, absolute).replaceAll(path.sep, '/'), content });
        } catch {
          // 읽는 사이 지워졌거나 이진 파일이면 건너뛴다
        }
      }
    }
  }
  await walk(root);
  return files;
}

/**
 * kind: 'docs' 요구사항의 인수 조건을 맞춰볼 문서(README.md·docs/**\/*.md)를 읽는다(ADR-103). "문서" 탭(ADR-094)이
 * 이미 같은 범위를 다루므로 그 탭의 listDocsDirFiles를 그대로 재사용한다 — 실제 매칭(키워드 추출·제목/문단 비교)은
 * 순수 함수(submission-checklist.ts의 matchAcceptanceAgainstDocs)에 맡기고 여기서는 파일만 모은다.
 */
async function scanWorkingCopyDocSources(root: string): Promise<DocMatchSource[]> {
  const workspace = new Workspace(root);
  const rootFiles = await workspace.list('.', 1).catch(() => [] as string[]);
  const readmeName = rootFiles.find((file) => /^readme\.md$/i.test(file));
  const docsFiles = await listDocsDirFiles(workspace);
  const paths = [...(readmeName ? [readmeName] : []), ...docsFiles];
  const sources = await Promise.all(paths.map(async (docPath) => ({ path: docPath, content: await workspace.read(docPath).catch(() => '') })));
  return sources.filter((source) => source.content.length > 0);
}

export interface RequirementsExtractionInput {
  /** 붙여넣은 명세 글 */
  specText?: string;
  /** 세션 작업 복사본의 파일 경로(예: 과제.md, README.md, docs/spec.md) */
  filePath?: string;
  /** 저장소 이슈 번호. 있으면 이슈 제목·본문을 명세로 쓴다 */
  issueNumber?: number;
  /** "스펙을 고치고 다시 뽑기": 지난 추출의 질문과 답을 스펙 끝에 덧붙여 다시 추출한다(Spec Kit의 /clarify 응답 반영과 같은 자리) */
  answers?: Array<{ question: string; answer: string }>;
}

export interface RequirementsExtractionPreview {
  requirements: Requirement[];
  questions: string[];
  /**
   * 추출 모델을 불러 얻었는지(model), 도구 없는 단발 호출을 지원하지 않는 백엔드거나 모델 호출이 실패해 결정론적
   * 파서로 대신했는지(fallback), b-studio가 이미 발행한 이슈(관리형 영역)를 모델 호출 없이 그대로 되읽었는지(managed —
   * 저장소 이슈 가져오기가 추적 이슈의 표까지 모델에 넘기면 모델이 인수 조건을 지어냈다, 버그 리포트 참고)
   */
  source: 'model' | 'fallback' | 'managed';
  /** source가 fallback·managed일 때만 있다. 화면이 그대로 보여 준다 */
  reason?: string;
  /** 명세가 경로처럼 언급한 파일(seed/seed.json 등)이 작업 복사본에 있는지·크기·미리보기 */
  referencedFiles: ReferencedFile[];
  /** 요구사항으로 만들지 않고 뺀 "범위 밖" 항목(결정론적 대체 파서는 만들지 못한다) */
  outOfScope: string[];
  /** "## 가정" 절 초안(데이터 규모·동시성/트래픽·성능 관련 제약, 결정론적 대체 파서는 만들지 못한다) */
  assumptions: string[];
  /** "사람이 할 일"로 걸러낸 절차(저장소 권한·협업자 추가, 이메일 제출 등) — 요구사항이 아니다, 읽기 전용으로만 보여 준다 */
  manualSteps: string[];
  /** docs/requirements.md가 이미 있어 재추출 병합(제목·EARS 유사도로 기존 id를 지킨다)을 했을 때만 있다. 화면의 "무엇이 바뀌는가" 미리보기가 쓴다 */
  diff?: RequirementDiffEntry[];
}

/** 지금 저장된 docs/requirements.md가 있으면 그 요구사항 목록을, 없으면 빈 배열을 읽는다(재추출 병합 기준점) */
async function readSavedRequirements(session: Session): Promise<Requirement[]> {
  const raw = await readTrustedRequirementsDocument(session);
  if (raw === undefined) return [];
  return parseRequirementsMarkdown(raw).requirements;
}

const REQUIREMENTS_DRAFT_FILE = path.join('.git', 'b-studio', 'requirements-draft.json');

/**
 * 추출 결과를 세션 상태 폴더에 남긴 모양. `.git/` 아래라 커밋에도, 에이전트 도구에도, 체크포인트로
 * 되돌리기(`git reset --hard`·`git clean -fd`는 `.git/` 안을 건드리지 않는다, ADR-099)에도 걸리지 않는다.
 *
 * ADR-097 개정: 처음에는 "저장(apply)하지 않은 추출 결과"만 담아 apply에 성공하면 지웠다(배너로 "이어서
 * 보기/버리기"만 보여줬다). 이제는 "지우기"를 직접 누르기 전까지 끝까지 보관해, apply한 뒤에도 사람이
 * 답한 질문·추천 값·편집 내용까지 그대로 남긴다(요구사항 탭의 "추출 결과" 하위 화면이 항상 보여준다).
 */
export interface PersistedRequirementsExtractionDraft extends RequirementsExtractionPreview {
  /** 이 추출(또는 재추출)이 완료된 시각. 재추출하면 그 시점으로 갱신되고 answers·recommendations는 비워진다 */
  savedAt: string;
  /** 이 파일에 가장 마지막으로 쓴 시각(재추출·자동 저장·apply 모두 갱신한다) — 상태줄이 "저장한 뒤 바뀜"을 판단하는 기준 */
  updatedAt: string;
  /** docs/requirements.md로 저장(apply)한 시각. 저장한 적이 없으면 없다("아직 저장 안 함") */
  appliedAt?: string;
  /**
   * 이 추출에 쓴 원래 입력(답변은 뺀다 — answers로 따로 관리한다). "스펙을 고치고 다시 뽑기"가 새로고침·서버
   * 재시작 뒤에도 같은 명세로 재추출할 수 있게 한다(ImportFlow가 들고 있던 specText 등 화면 상태에 더는 의존하지 않는다)
   */
  sourceInput?: Pick<RequirementsExtractionInput, 'specText' | 'filePath' | 'issueNumber'>;
  /** "모호한 점" 질문 인덱스(문자열 키) → 사람이 입력한 답. 자동 저장(PATCH)이 채운다 */
  answers?: Record<string, string>;
  /** 질문 인덱스(문자열 키) → "추천 값으로 채우기"가 받은 추천. 자동 저장이 채운다 */
  recommendations?: Record<string, Recommendation>;
  /** recommendations를 받았을 때 그 출처(web=실제 검색, model=모델 지식만) */
  recommendationSource?: 'web' | 'model';
}

const TERMINAL_DRAFT_FILE = path.join('.git', 'b-studio', 'terminal-draft.json');

/** 터미널 CLI 입력창에 쓰다 만 글의 저장 파일(ADR-237). 세션 상태 폴더 안이라 세션을 지우면 같이 지워진다 */
function terminalDraftFile(session: Session): string {
  return path.join(stateDirOf(session.snapshot), TERMINAL_DRAFT_FILE);
}

function requirementsDraftFile(session: Session): string {
  return path.join(stateDirOf(session.snapshot), REQUIREMENTS_DRAFT_FILE);
}

async function readRequirementExtractionDraftFile(session: Session): Promise<PersistedRequirementsExtractionDraft | undefined> {
  try {
    return JSON.parse(await readFile(requirementsDraftFile(session), 'utf8')) as PersistedRequirementsExtractionDraft;
  } catch {
    return undefined;
  }
}

async function writeRequirementExtractionDraftFile(session: Session, draft: PersistedRequirementsExtractionDraft): Promise<void> {
  // 임시 파일에 쓴 뒤 이름을 바꾼다(Rust). 쓰는 도중 멈춰도 이전 파일이 남는다
  await writeSidecar(requirementsDraftFile(session), `${JSON.stringify(draft, null, 2)}\n`, 0o600);
}

/** 지금 남아 있는 추출 결과를 돌려준다("추출 결과" 하위 화면이 항상 보여준다). 없으면 undefined */
export async function getSessionRequirementExtractionDraft(id: string): Promise<PersistedRequirementsExtractionDraft | undefined> {
  return readRequirementExtractionDraftFile(requireSession(id));
}

/**
 * docs/requirements.md로 저장(apply)한 내용을 추출 결과에 그대로 반영하고 appliedAt을 남긴다(ADR-097 개정 — apply는
 * 더는 추출 결과를 지우지 않는다). 저장 안 한 추출 결과가 아예 없었다면(드문 경로 — 가져오기 화면을 거치지 않고 다른
 * 자리에서 바로 적용한 경우) 지금 저장한 내용 그대로 새 draft를 만든다, 지어내지 않고 있는 값만 채운다.
 */
async function markRequirementExtractionDraftApplied(
  session: Session,
  applied: { requirements: Requirement[]; assumptions: string[]; manualSteps: string[] },
): Promise<void> {
  const now = new Date().toISOString();
  const current = await readRequirementExtractionDraftFile(session);
  const next: PersistedRequirementsExtractionDraft = current
    ? { ...current, ...applied, appliedAt: now, updatedAt: now }
    : { ...applied, questions: [], source: 'model', referencedFiles: [], outOfScope: [], savedAt: now, updatedAt: now, appliedAt: now };
  await writeRequirementExtractionDraftFile(session, next);
}

/**
 * 요구사항 하나의 증거를 모아 상태·확신·대화창 채우기 글까지 합친다. 내용이 드리프트됐거나(hash 불일치) 개정 후 새 증거가 없으면
 * "재확인 필요"로 매긴다. 발행된 이슈 번호가 있으면(ADR-092) 프리필에 안내를 덧붙이고 issue 필드를 채운다.
 * kind: 'docs' 요구사항은 docSources(README.md·docs/**\/*.md)가 있으면 인수 조건을 그 문서와 맞춰 docEvidence를
 * 만든다(ADR-103) — 그 밖의 kind는 문서 매칭을 하지 않는다(테스트·게이트가 있는데 억지로 문서로도 통과시키지 않는다).
 */
export function evaluateRequirement(
  requirement: Requirement,
  checkpoints: readonly CheckpointRef[],
  testFiles: readonly ScannedFile[],
  gateChecks: readonly GateCheckResult[],
  issueNumber?: number,
  testRun?: TestRunEvidence,
  docSources?: readonly DocMatchSource[],
  testRunRows: readonly MatrixTestRunRow[] = [],
): RequirementView {
  const docEvidence: DocEvidence | undefined = requirement.kind === 'docs' && docSources ? matchAcceptanceAgainstDocs(requirement.acceptance, docSources) : undefined;
  const evidenceBase: RequirementEvidence = {
    checkpoints: findCheckpointMentions(checkpoints, requirement.id),
    tests: scanTestFilesForRequirementId(testFiles, requirement.id),
    gateChecks: findGateCheckMentions(gateChecks, requirement.id),
    ...(testRun ? { testRun } : {}),
    ...(docEvidence ? { docEvidence } : {}),
  };
  // 시나리오가 있는 요구사항은 자동 근거(테스트·게이트)로 시나리오가 전부 확인돼야 검증됨이 된다(ADR-155, ADR-147
  // 결정 2를 대체). 아직 확인 못 한 시나리오 id를 missingScenarios로 증거에 얹으면 computeRequirementStatus가 그것을 보고
  // 판정하고, 요구사항 카드는 "남은 것"을 보여준다. 시나리오 평가에는 이 필드가 없어 재귀로 걸리지 않는다
  const missingScenarios = findUnverifiedScenarioIds(requirement, checkpoints, testFiles, gateChecks, testRunRows, evidenceBase);
  // 발견은 됐지만 지금 체크포인트의 게이트 실행에 결과가 하나도 없는 테스트(다그푸딩 마찰 152) — 상태는 바꾸지 않고
  // "검증됨이어도 이 테스트는 실제로 이번 판정에 기여하지 않았다"를 근거로만 덧붙인다
  const unexecutedTests = findUnexecutedTests(requirement.id, testRunRows);
  const evidence: RequirementEvidence = {
    ...evidenceBase,
    ...(missingScenarios.length > 0 ? { missingScenarios } : {}),
    ...(unexecutedTests.length > 0 ? { unexecutedTests } : {}),
  };
  const status = computeRequirementStatus(evidence, requirement);
  const workPrefill = annotateWithIssue(buildRequirementWorkPrefill(requirement), requirement, issueNumber);
  return {
    ...requirement,
    status,
    confidence: requirementConfidence(status),
    evidence,
    workPrefill,
    verifiedBy: requirementVerificationSource(evidence, requirement),
    lint: lintRequirement(requirement),
    ready: requirementIsReady(requirement),
    ...(issueNumber !== undefined ? { issue: issueNumber } : {}),
  };
}

/**
 * 테스트 근거의 기준 체크포인트(ADR-156): 가장 최근의, 문서 체크포인트(`Workflow-Verify: docs`)가 아닌 체크포인트.
 * 문서 체크포인트는 문서 경로(docs/**, 루트 *.md, .github/pull_request_template.md)만 담도록 commitWorkingCopyDocs·
 * protectPendingDocsBeforeDiscard가 강제하므로 코드 동작을 바꾸지 못한다 — 요구사항 저장·사람 확인 저장·이슈 발행·세션 재개로
 * 문서 체크포인트가 맨 앞에 놓여도 "그 실행이 찍힌 sha"를 비교하는 기준은 옮겨 가지 않아야 한다.
 * `Workflow-Verify: light` 체크포인트는 코드를 바꾸고 테스트를 안 돌렸으므로 건너뛰지 않는다(근거가 닫히는 게 맞다).
 * 체크포인트가 전부 문서 체크포인트면 가장 오래된 것을 쓴다 — 그 위에 문서 체크포인트가 더 쌓여도 기준이 움직이지 않는다.
 * 근거를 찍는 쪽(collectGateTestReports)과 비교하는 쪽(요구사항 상태·올리기 전 점검)이 모두 이 함수를 쓴다.
 * 입력은 최신순(session.snapshot.checkpoints의 순서)이다.
 *
 * 건너뛰는 것은 문서 체크포인트 전부가 아니라, **b-studio가 직접 쓰는 요구사항 기록**(EVIDENCE_NEUTRAL_FILES)만 바꾼 것뿐이다.
 * 건너뛴다는 것은 "이 체크포인트는 테스트 결과를 바꿀 수 없다"고 보는 것인데, `docs/**`라는 경로만으로는 그렇게 말할 수 없다 —
 * 문서의 API 명세를 읽어 검사하는 테스트가 있을 수 있고, 세션 재개는 끊긴 실행이 고친 문서를 게이트 없이 문서 체크포인트로 남긴다.
 * 표시(`verify: 'docs'`)가 잘못 붙었거나 파일 목록을 모를 때도 건너뛰지 않는다(근거가 닫히는 쪽).
 */
export function evidenceBaseCheckpoint<T extends { verify?: string; files?: readonly string[]; outsideFiles?: number }>(checkpoints: readonly T[]): T | undefined {
  return checkpoints.find((checkpoint) => !isEvidenceNeutralCheckpoint(checkpoint)) ?? checkpoints[checkpoints.length - 1];
}

/**
 * 테스트 근거에 영향을 주지 않는다고 보는 파일: 요구사항 문서와 이슈 발행 기록. 둘 다 b-studio가 화면 동작(요구사항 저장,
 * 사람 확인 저장·취소, 이슈 발행)으로 직접 쓰는 기록이고, 요구사항 내용이 바뀐 것은 요구사항마다 "재확인 필요"로 따로 잡는다
 */
const EVIDENCE_NEUTRAL_FILES: ReadonlySet<string> = new Set([REQUIREMENTS_FILE, REQUIREMENT_ISSUES_FILE]);

/**
 * 문서 체크포인트 표시가 있고, 바꾼 파일이 하나 이상이며 전부 요구사항 기록인 체크포인트.
 * files는 프로젝트 폴더 기준이라 폴더 밖 변경이 빠진다 — 폴더 밖에서도 바꾼 것이 있으면(outsideFiles) 건너뛰지 않는다
 */
function isEvidenceNeutralCheckpoint(checkpoint: { verify?: string; files?: readonly string[]; outsideFiles?: number }): boolean {
  return (
    checkpoint.verify === 'docs' &&
    (checkpoint.outsideFiles ?? 0) === 0 &&
    checkpoint.files !== undefined &&
    checkpoint.files.length > 0 &&
    checkpoint.files.every((file) => EVIDENCE_NEUTRAL_FILES.has(file))
  );
}

/** 세션의 근거 기준 체크포인트(evidenceBaseCheckpoint)와 커밋하지 않은 변경 수를 한 번에 모은다. 테스트 탭 실행이 그 체크포인트의 증거인지 비교하는 데 쓴다 */
async function headForTestEvidence(session: Session): Promise<{ head?: { sha: string; shortSha: string }; pendingFilesCount: number }> {
  const checkpoint = evidenceBaseCheckpoint(session.snapshot.checkpoints);
  const pendingFilesCount = (await session.checkpoints.pendingFiles()).length;
  return { head: checkpoint && { sha: checkpoint.sha, shortSha: checkpoint.shortSha }, pendingFilesCount };
}

/** 요구사항 상태가 어느 체크포인트를 기준으로 했는지와, 그 기준에 아직 반영되지 않은 변경이 있는지 */
export interface RequirementEvidenceBasis {
  /** 기준 체크포인트(문서 체크포인트를 건너뛴 가장 최근 체크포인트, evidenceBaseCheckpoint)의 짧은 sha. 체크포인트가 하나도 없으면 없다 */
  shortSha?: string;
  /** 에이전트 실행이 진행 중이라 미체크포인트 변경이 실행의 것으로 보이는지 */
  runInProgress: boolean;
  /** 작업 복사본에 아직 어느 체크포인트에도 없는 변경이 있는지(실행 중이면 이 변경은 검증 상태에 반영되기 전이다) */
  pendingChanges: boolean;
}

/**
 * "마지막 체크포인트가 무엇을 검증했는가"(요구사항 상태·시나리오 누락·추적 매트릭스)를 물을 때 테스트 실행 기록을 근거로
 * 인정할지 정하는 미체크포인트 변경 수. 에이전트 실행이 진행 중이면 그 변경은 아직 어느 체크포인트에도 속하지 않고,
 * 게이트를 통과하면 테스트가 다시 돌아 새 결과로 바뀌며 통과하지 못하면 버려져 HEAD가 그대로이므로 0으로 본다.
 * 실행 중이 아니면(되살린 보관본·내 폴더 모드에서 사용자가 고친 파일) 그대로 돌려줘 근거로 인정하지 않는다.
 * "지금 작업 복사본을 내보내도 되는가"(올리기 전 점검)는 이 함수를 쓰지 않고 실제 변경 수를 그대로 쓴다.
 */
export function evidencePendingFilesCount(pendingFilesCount: number, agentRunActive: boolean): number {
  return agentRunActive ? 0 : pendingFilesCount;
}

/**
 * 프리필 글의 "[R4] 제목" 첫머리에 발행된 이슈 번호를 "(#12)"로 붙인다("이 요구사항 작업"·"전체 계획 세우기" 프리필,
 * ADR-092) — 세션이 이 텍스트로 커밋을 남기면 PR 본문의 `Closes #12`로 이어진다. requirements.ts의 공용 프리필
 * 함수는 건드리지 않고(다른 에이전트가 동시에 그 파일을 고치는 중이라 충돌을 줄인다) 결과 문자열만 studio 쪽에서 덧붙인다.
 */
export function annotateWithIssue(prefill: string, requirement: Pick<Requirement, 'id' | 'title'>, issueNumber: number | undefined): string {
  if (issueNumber === undefined) return prefill;
  const bullet = `[${requirement.id}] ${requirement.title}`;
  return prefill.replace(bullet, `${bullet} (#${issueNumber})`);
}

/** 세션의 체크포인트를 requirements.ts의 CheckpointRef 모양(createdAt 포함)으로 옮긴다. 증거 신선도(재확인 필요 해제) 판정에 쓴다 */
function sessionCheckpointRefs(session: Session): CheckpointRef[] {
  return session.snapshot.checkpoints.map((checkpoint) => ({ sha: checkpoint.sha, shortSha: checkpoint.shortSha, message: checkpoint.message, createdAt: checkpoint.createdAt }));
}

interface RequirementEvaluationContext {
  checkpoints: CheckpointRef[];
  testFiles: ScannedFile[];
  gateChecks: GateCheckResult[];
  docSources: DocMatchSource[];
  testServices: TestServiceView[];
  head?: { sha: string; shortSha: string };
  /** 테스트 실행 기록을 근거로 인정할지 정하는 미체크포인트 변경 수(evidencePendingFilesCount) */
  pendingFilesCount: number;
  evidenceBasis: RequirementEvidenceBasis;
  /** 지금 체크포인트에서 돈 테스트 탭 실행을 테스트 단위로 펼친 목록(missingScenarios 계산에 쓴다) */
  testRunRows: MatrixTestRunRow[];
}

/**
 * 요구사항 평가(evaluateRequirement)가 요구사항마다 되풀이해 쓰는 입력(체크포인트·테스트 파일·게이트 결과·문서
 * 소스·테스트 탭 실행 증거)을 한 번만 모은다. getSessionRequirements·applySessionRequirements·사람 확인
 * 저장/취소가 모두 이 자리를 쓴다(저장소 I/O를 세 번 따로 하지 않는다)
 */
async function buildRequirementEvaluationContext(session: Session, { strict = false }: { strict?: boolean } = {}): Promise<RequirementEvaluationContext> {
  const [testFiles, docSources, testServices, headInfo] = await Promise.all([
    scanWorkingCopyTestFiles(session.project.root),
    scanWorkingCopyDocSources(session.project.root),
    Promise.all(session.project.managed.map(([name]) => buildTestServiceView(session, name))),
    headForTestEvidence(session),
  ]);
  // session.run은 에이전트 실행(sendRequest)만 잡는다. snapshot.running은 되돌리기·내보내기·테스트 실행에서도 true라 쓰지 않는다
  const runInProgress = session.run !== undefined;
  const pendingFilesCount = strict ? headInfo.pendingFilesCount : evidencePendingFilesCount(headInfo.pendingFilesCount, runInProgress);
  return {
    checkpoints: sessionCheckpointRefs(session),
    testFiles,
    gateChecks: (session.lastGateChecks ?? []).map((check) => ({ name: check.name, ok: check.ok })),
    docSources,
    testServices,
    head: headInfo.head,
    pendingFilesCount,
    evidenceBasis: { ...(headInfo.head ? { shortSha: headInfo.head.shortSha } : {}), runInProgress, pendingChanges: headInfo.pendingFilesCount > 0 },
    testRunRows: buildMatrixTestRunRows(testServices, headInfo.head, pendingFilesCount),
  };
}

function evaluateRequirementWithContext(requirement: Requirement, context: RequirementEvaluationContext, issueNumber?: number): RequirementView {
  return evaluateRequirement(
    requirement,
    context.checkpoints,
    context.testFiles,
    context.gateChecks,
    issueNumber,
    buildRequirementTestRunEvidence(context.testServices, requirement.id, context.head, context.pendingFilesCount),
    context.docSources,
    context.testRunRows,
  );
}

/** 세션의 docs/requirements.md를 읽어 체크포인트·테스트 파일·게이트 결과·문서에서 증거를 모으고 상태를 매긴다. "명세" 탭이 연다 */
export async function getSessionRequirements(id: string, { strict = false }: { strict?: boolean } = {}): Promise<RequirementsSnapshot> {
  const session = requireSession(id);
  const draft = await getSessionRequirementExtractionDraft(id);
  const raw = await readTrustedRequirementsDocument(session);
  if (raw === undefined) return { exists: false, requirements: [], assumptions: [], manualSteps: [], ...(draft ? { draft } : {}) };
  const { requirements, assumptions, manualSteps } = parseRequirementsMarkdown(raw);
  if (requirements.length === 0) return { exists: true, requirements: [], assumptions, manualSteps, ...(draft ? { draft } : {}) };

  // 사이드카 파일만 읽는다(원격·토큰 없이도 동작한다) — 발행한 적이 없으면 빈 채로 빠르게 끝난다
  const [issueNumbers, context] = await Promise.all([
    publishedIssueNumbers(session.project.root, requirements.map((requirement) => requirement.id)).catch(() => ({}) as Record<string, number>),
    buildRequirementEvaluationContext(session, { strict }),
  ]);

  const views = requirements.map((requirement) => evaluateRequirementWithContext(requirement, context, issueNumbers[requirement.id]));
  const statusById = Object.fromEntries(views.map((view) => [view.id, view.status]));
  const mustHaves = requirements.filter((requirement) => requirement.priority === 'must');
  return {
    exists: true,
    requirements: views,
    ready: requirementsReadyBadge(requirements),
    coverage: summarizeCoverage(requirements, statusById),
    ...(mustHaves.length > 0 ? { allMustHavesPrefill: annotateAllMustHavesPrefill(buildAllMustHavesPrefill(requirements), requirements, issueNumbers) } : {}),
    assumptions,
    manualSteps,
    evidenceBasis: context.evidenceBasis,
    ...(draft ? { draft } : {}),
  };
}

/** buildAllMustHavesPrefill의 "- [R4] 제목" 줄마다 발행된 이슈 번호가 있으면 "(#12)"를 붙인다(annotateWithIssue와 같은 이유) */
export function annotateAllMustHavesPrefill(prefill: string, requirements: readonly Requirement[], issueNumbers: Readonly<Record<string, number>>): string {
  let text = prefill;
  for (const requirement of requirements) {
    const issue = issueNumbers[requirement.id];
    if (issue === undefined) continue;
    text = annotateWithIssue(text, requirement, issue);
  }
  return text;
}

const ApplyRequirementSchema = RequirementSchema;
const ApplyRequirementsSchema = z.object({
  requirements: z.array(ApplyRequirementSchema).min(1).max(MAX_REQUIREMENTS),
  assumptions: z.array(AssumptionSchema).max(MAX_ASSUMPTIONS).default([]),
  manualSteps: z.array(ManualStepItemSchema).max(MAX_MANUAL_STEPS).default([]),
});

/**
 * 요구사항(+가정+사람이 할 일)을 docs/requirements.md로 저장한다(세션 작업 복사본 — 다음 체크포인트·PR에 그대로 실린다).
 * 저장 전에 이미 저장돼 있던 값을 id로 찾아 개정 관련 필드(rev·hash·revisedAt)를 물려받고(carryForwardRequirementRevision),
 * 내용 해시가 달라졌으면 개정을 올린다(reviseRequirementIfChanged) — 클라이언트가 이 필드들을 안 보내도(대개 그렇다)
 * 서버가 기준점을 잃지 않는다. "사람이 할 일"로 보이는 요구사항은 결정론적 가드로 한 번 더 걸러 manualSteps로 옮긴다
 * (화면이 걸러 보내지 않았어도 파일에 요구사항으로 남지 않는다). 저장 시점의 증거로 상태를 다시 매겨 사람이 읽는 상태
 * 줄에 스냅샷으로 남긴다(다시 열 때는 항상 증거로 새로 계산한다).
 */
/** 저장 요청의 요구사항마다 시나리오 id 앞부분을 요구사항 id에 맞춘다. 모양이 다르면(검증이 거를 값) 그대로 둔다 */
function alignScenarioIdsInInput(input: unknown): unknown {
  if (!input || typeof input !== 'object' || !Array.isArray((input as { requirements?: unknown }).requirements)) return input;
  const requirements = (input as { requirements: unknown[] }).requirements.map((requirement) => {
    if (!requirement || typeof requirement !== 'object') return requirement;
    const candidate = requirement as { id?: unknown; scenarios?: unknown };
    if (typeof candidate.id !== 'string' || !Array.isArray(candidate.scenarios)) return requirement;
    if (!candidate.scenarios.every((scenario) => scenario && typeof scenario === 'object' && typeof (scenario as { id?: unknown }).id === 'string')) return requirement;
    return alignScenarioIds(candidate as { id: string; scenarios: Array<{ id: string }> });
  });
  return { ...(input as object), requirements };
}

export async function applySessionRequirements(id: string, input: unknown): Promise<RequirementsSnapshot> {
  const session = requireSession(id);
  if (session.snapshot.status !== 'ready') throw new StudioError(409, '샌드박스가 준비된 뒤에 저장할 수 있습니다');
  // 에이전트 실행이 도는 동안은 받지 않는다: 저장하면 재확인 판정 필드(hash·revisedAt)가 바뀌는데, 게이트는 실행 전 문서와
  // 견주어 그것을 실행이 바꾼 것으로 보고 실행을 실패시킨다(ADR-157). 조용히 받아 두고 긴 실행을 되돌리는 것보다 지금 알린다
  session.life.claims.rejectBusy('save_requirements');
  // 화면이 보낸 시나리오 id가 요구사항 id와 어긋나면(재추출 병합이 요구사항 id만 바꾼 경우) 검증 전에 맞춘다
  const parsed = ApplyRequirementsSchema.safeParse(alignScenarioIdsInInput(input));
  if (!parsed.success) throw new StudioError(400, `요구사항 형식이 올바르지 않습니다: ${parsed.error.issues.map((issue) => `${issue.path.join('.')}: ${issue.message}`).join('; ')}`);
  const ids = parsed.data.requirements.map((requirement) => requirement.id);
  if (new Set(ids).size !== ids.length) throw new StudioError(400, '요구사항 id가 중복됩니다');

  const savedById = new Map((await readSavedRequirements(session)).map((requirement) => [requirement.id, requirement]));
  const now = new Date().toISOString();
  const { requirements: guarded, manualSteps: guardedManualSteps } = partitionManualSteps(parsed.data.requirements, parsed.data.manualSteps);
  // 이 id로 docs/requirements.md에 저장된 적이 한 번도 없으면(savedById에 없다), 들어온 값이 들고 있는
  // rev·hash·revisedAt은 이 파일의 이전 상태가 아니다(다른 세션의 추출 결과 사이드카를 이어받았을 수 있다) —
  // carryForwardRequirementRevision에 넘기기 전에 버려서 진짜 첫 저장(개정 1, revisedAt 없음)으로 본다
  const revisedRequirements = guarded.map((requirement) => {
    const previouslySaved = savedById.get(requirement.id);
    return reviseRequirementIfChanged(carryForwardRequirementRevision(discardRevisionIfNeverSaved(requirement, previouslySaved), previouslySaved), now);
  });

  const context = await buildRequirementEvaluationContext(session);
  const statusById = Object.fromEntries(revisedRequirements.map((requirement) => [requirement.id, evaluateRequirementWithContext(requirement, context).status]));

  const markdown = serializeRequirementsMarkdown(revisedRequirements, statusById, parsed.data.assumptions, guardedManualSteps);
  await new Workspace(session.project.root).write(REQUIREMENTS_FILE, markdown);
  // 작업 복사본에만 쓰고 끝나면 "나눠서 병렬로 하기"가 프로젝트 원본에서 레인을 시작할 때 이 저장이 통째로 사라진다
  // (docs/가 git status에 커밋 안 된 채로 남는다). 검증 게이트 없이 바로 체크포인트로 남겨 다음 체크포인트·분해·PR에
  // 그대로 실리게 한다. 실패해도(시크릿 오탐 등) 저장 자체는 이미 끝났으므로 화면에는 알리지 않고 로그만 남긴다
  await commitWorkingCopyDocs(id, [REQUIREMENTS_FILE], `docs: 요구사항을 정리한다${requirementRangeLabel(revisedRequirements.map((requirement) => requirement.id))}`).catch(
    (error: unknown) => {
      console.error(`[b-studio] 세션 ${id}의 요구사항 문서 체크포인트를 남기지 못했습니다`, error);
    },
  );
  // 저장했다고 추출 결과를 지우지 않는다(ADR-097 개정) — appliedAt만 남겨 "추출 결과" 화면이 계속 보여준다.
  // 실패해도 docs/requirements.md 저장 자체는 이미 끝났으므로 화면에는 알리지 않고 로그만 남긴다
  await markRequirementExtractionDraftApplied(session, { requirements: revisedRequirements, assumptions: parsed.data.assumptions, manualSteps: guardedManualSteps }).catch(
    (error: unknown) => {
      console.error(`[b-studio] 세션 ${id}의 요구사항 추출 결과에 저장 시각을 남기지 못했습니다`, error);
    },
  );
  return getSessionRequirements(id);
}

const MANUAL_VERIFICATION_NOTE_MAX = 500;

/** 요구사항 목록을 다시 저장하고 문서 체크포인트를 남긴다(사람 확인 남기기·취소가 공유하는 마무리 단계) */
async function writeAndCommitRequirements(
  id: string,
  session: Session,
  requirements: readonly Requirement[],
  assumptions: readonly string[],
  manualSteps: readonly string[],
  commitMessage: string,
): Promise<void> {
  const context = await buildRequirementEvaluationContext(session);
  const statusById = Object.fromEntries(requirements.map((requirement) => [requirement.id, evaluateRequirementWithContext(requirement, context).status]));
  const markdown = serializeRequirementsMarkdown(requirements, statusById, assumptions, manualSteps);
  await new Workspace(session.project.root).write(REQUIREMENTS_FILE, markdown);
  await commitWorkingCopyDocs(id, [REQUIREMENTS_FILE], commitMessage).catch((error: unknown) => {
    console.error(`[b-studio] 세션 ${id}의 요구사항 문서 체크포인트를 남기지 못했습니다`, error);
  });
}

/**
 * 사람이 "직접 확인함"을 누른다(owner/admin만, 라우트의 authorizeSession이 막는다, ADR-103). 테스트·게이트가 돌지
 * 않는 요구사항(문서, 디자인과 눈으로 맞춰 봐야 하는 UI, could 우선순위 항목 등)도 사람이 직접 보고 확인했다는
 * 사실을 "누가·언제·어느 체크포인트·무엇을 어떻게"로 docs/requirements.md에 남긴다(저장소에 같이 커밋돼 PR에도
 * 실린다). 지금 체크포인트(HEAD)가 없으면 가리킬 시점이 없으므로 받지 않는다. 실패한 테스트·게이트는 이 기록으로
 * 절대 뒤집지 않는다 — computeRequirementStatus가 게이트·테스트 탭 실행을 항상 먼저 본다.
 */
export async function markRequirementManualVerification(id: string, requirementId: string, input: { note: string }, by: string): Promise<RequirementsSnapshot> {
  const session = requireSession(id);
  if (session.snapshot.status !== 'ready') throw new StudioError(409, '샌드박스가 준비된 뒤에 확인할 수 있습니다');
  // 에이전트 실행이 도는 동안은 받지 않는다: 게이트가 실행 전 문서와 견주어 이 기록을 실행이 넣은 것으로 오인하고(ADR-157),
  // 같은 문서를 에이전트도 쓰고 있어 서로 덮어쓸 수 있다
  session.life.claims.rejectBusy('manual_verify');
  const note = input.note?.trim() ?? '';
  if (!note) throw new StudioError(400, '무엇을 어떻게 확인했는지 메모를 적어야 합니다');
  if (note.length > MANUAL_VERIFICATION_NOTE_MAX) throw new StudioError(400, `메모는 ${MANUAL_VERIFICATION_NOTE_MAX}자 이내로 적어 주세요`);
  const checkpoint = evidenceBaseCheckpoint(session.snapshot.checkpoints);
  if (!checkpoint) throw new StudioError(409, '체크포인트가 하나도 없어 확인한 시점을 남길 수 없습니다 — 먼저 체크포인트를 만들어 주세요');

  const raw = await readTrustedRequirementsDocument(session);
  if (raw === undefined) throw new StudioError(404, 'docs/requirements.md가 없습니다');
  const { requirements, assumptions, manualSteps } = parseRequirementsMarkdown(raw);
  if (!requirements.some((requirement) => requirement.id === requirementId)) throw new StudioError(404, '요구사항을 찾을 수 없습니다');

  const manualVerification: ManualVerification = { by, at: new Date().toISOString().slice(0, 10), sha: checkpoint.shortSha, note };
  const updated = requirements.map((requirement) => (requirement.id === requirementId ? { ...requirement, manualVerification } : requirement));
  await writeAndCommitRequirements(id, session, updated, assumptions, manualSteps, `docs: ${requirementId} 사람 확인을 남긴다`);
  return getSessionRequirements(id);
}

/** "확인 취소" — manualVerification을 지운다. 이미 없으면(두 번 눌렀거나 다른 사람이 먼저 지웠으면) 그냥 지금 상태를 돌려준다 */
export async function clearRequirementManualVerification(id: string, requirementId: string): Promise<RequirementsSnapshot> {
  const session = requireSession(id);
  if (session.snapshot.status !== 'ready') throw new StudioError(409, '샌드박스가 준비된 뒤에 확인을 취소할 수 있습니다');
  session.life.claims.rejectBusy('manual_clear');
  const raw = await readTrustedRequirementsDocument(session);
  if (raw === undefined) throw new StudioError(404, 'docs/requirements.md가 없습니다');
  const { requirements, assumptions, manualSteps } = parseRequirementsMarkdown(raw);
  const target = requirements.find((requirement) => requirement.id === requirementId);
  if (!target) throw new StudioError(404, '요구사항을 찾을 수 없습니다');
  if (!target.manualVerification) return getSessionRequirements(id);

  const updated = requirements.map((requirement) => (requirement.id === requirementId ? { ...requirement, manualVerification: undefined } : requirement));
  await writeAndCommitRequirements(id, session, updated, assumptions, manualSteps, `docs: ${requirementId} 사람 확인을 취소한다`);
  return getSessionRequirements(id);
}

// ---------------------------------------------------------------------------
// "문서" 탭(ADR-094): 세션 작업 복사본의 docs/**/*.md·README.md·CHANGELOG.md·CONTRIBUTING.md를 보여 주고,
// 그 자리에서 고쳐 쓴다(저장 즉시 작업 복사본에 반영 — 다음 체크포인트·PR에 그대로 실린다). 새 문서 템플릿·색인 갱신은
// 웹 화면과 함께 쓸 곳이 없어 지웠다(#1560). packages/agent/src/docs.ts는 문서 요약(제목 뽑기)만 맡고, 여기는 파일 IO만 한다.
// ---------------------------------------------------------------------------

/** 문서로 보는 세션 작업 복사본 루트의 파일 이름(docs/ 밖에서는 이 세 개만) */
const ROOT_DOC_NAMES = ['README.md', 'CHANGELOG.md', 'CONTRIBUTING.md'];

export interface DocEntry {
  path: string;
  title: string;
}

export interface DocsTree {
  docs: DocEntry[];
}

/** 세션의 docs 디렉터리가 아직 없으면(새 프로젝트) 빈 배열로 본다 */
async function listDocsDirFiles(workspace: Workspace): Promise<string[]> {
  try {
    return (await workspace.list('docs', 10)).filter((entry) => !entry.endsWith('/') && entry.endsWith('.md'));
  } catch {
    return [];
  }
}

/**
 * 문서 경로가 이 탭이 다루는 범위 안인지(docs/**\/*.md 또는 루트의 세 파일). 그 밖은 코드 탭이 다룬다.
 * 문서 체크포인트의 isDocPath(사이드카 JSON 등 docs/** 전부)보다 좁다
 */
function isDocsTabPath(file: string): boolean {
  if (ROOT_DOC_NAMES.includes(file)) return true;
  return /^docs\/.+\.md$/.test(file);
}

/** "문서" 탭의 파일 목록. 각 파일의 첫 H1을 제목으로 보여 준다(없으면 파일 이름) */
export async function listSessionDocs(id: string): Promise<DocsTree> {
  const session = requireSession(id);
  const workspace = new Workspace(session.project.root);
  const rootFiles = await workspace.list('.', 1);
  const rootDocs = ROOT_DOC_NAMES.filter((name) => rootFiles.includes(name));
  const docsDirFiles = await listDocsDirFiles(workspace);
  const paths = [...rootDocs, ...docsDirFiles].sort();
  const docs = await Promise.all(
    paths.map(async (docPath) => {
      const content = await workspace.read(docPath).catch(() => '');
      return { path: docPath, title: buildDocSummary(docPath, content).title };
    }),
  );
  return { docs };
}

/** 문서 하나의 내용. 경로는 이 탭이 다루는 범위(docs/**\/*.md·루트 세 파일) 안이어야 한다 */
export async function readSessionDoc(id: string, file: string): Promise<{ path: string; content: string }> {
  const session = requireSession(id);
  if (!isDocsTabPath(file)) throw new StudioError(400, `${file}: 문서 탭은 docs/ 아래 마크다운과 README.md·CHANGELOG.md·CONTRIBUTING.md만 다룹니다`);
  const content = await new Workspace(session.project.root).read(file).catch(() => {
    throw new StudioError(404, '문서를 찾을 수 없습니다');
  });
  return { path: file, content };
}

/** 문서를 고쳐 쓴다(작업 복사본에 바로 반영 — 다음 체크포인트·PR에 그대로 실린다). 새 문서는 "새 문서"로 만든다 */
export async function writeSessionDoc(id: string, file: string, content: string): Promise<{ path: string; content: string }> {
  const session = requireSession(id);
  if (session.snapshot.status !== 'ready') throw new StudioError(409, '샌드박스가 준비된 뒤에 저장할 수 있습니다');
  if (!isDocsTabPath(file)) throw new StudioError(400, `${file}: 문서 탭은 docs/ 아래 마크다운과 README.md·CHANGELOG.md·CONTRIBUTING.md만 다룹니다`);
  // 요구사항 문서는 실행 중에 받지 않는다(applySessionRequirements와 같은 이유, ADR-157). 다른 문서는 그대로 받는다
  if (file === REQUIREMENTS_FILE) session.life.claims.rejectBusy('write_requirements_doc');
  await new Workspace(session.project.root).write(file, content);
  await commitDocTabChange(id, file, `docs: ${file} 내용을 고친다`);
  return { path: file, content };
}

/**
 * 문서 탭의 저장·새 문서·색인 갱신을 곧바로 문서 체크포인트로 남긴다(ADR-096). 커밋하지 않으면 작업 분해 레인이
 * 이 문서를 물려받지 못하고 PR에도 늦게 실린다. 실패해도(비밀 값 감지 등) 저장 자체는 되돌리지 않고 알림만 남긴다
 */
async function commitDocTabChange(id: string, file: string, message: string): Promise<void> {
  await commitWorkingCopyDocs(id, [file], message).catch((error: unknown) => {
    console.error(`[docs] ${file} 문서 체크포인트를 남기지 못했습니다: ${describe(error)}`);
  });
}

// ---------------------------------------------------------------------------
// "현황" 탭(ADR-098): 세션·요구사항·체크포인트를 다시 재지 않고 있는 그대로 재배열한다(읽기 전용 집계).
// 실제 모양 맞추기는 packages/agent의 순수 함수(buildProjectStatus)가 하고, 여기서는 세션이 들고 있는 조각들을
// 그 함수가 받는 모양으로 모으기만 한다.
// ---------------------------------------------------------------------------

export async function getSessionStatus(id: string): Promise<ProjectStatusView> {
  const session = requireSession(id);
  const snapshot = session.snapshot;
  const requirementsSnapshot = await getSessionRequirements(id).catch(() => ({ exists: false, requirements: [], assumptions: [], manualSteps: [] }) as RequirementsSnapshot);

  const input: ProjectStatusInput = {
    projectName: snapshot.projectName,
    running: snapshot.running,
    currentRequestSummary: snapshot.running ? session.record.lastRequest() : undefined,
    requirements: requirementsSnapshot.requirements.map((requirement) => ({
      id: requirement.id,
      title: requirement.title,
      priority: requirement.priority,
      status: requirement.status,
      ...(requirement.issue !== undefined ? { issue: requirement.issue } : {}),
    })),
    manualSteps: requirementsSnapshot.manualSteps,
    checkpoints: snapshot.checkpoints.slice(0, 5).map((checkpoint) => ({ shortSha: checkpoint.shortSha, message: checkpoint.message, createdAt: checkpoint.createdAt })),
    pullRequestUrl: snapshot.repository?.pullRequestUrl,
    reviewState: snapshot.review ? { state: snapshot.review.state, rounds: snapshot.review.rounds.length } : undefined,
    failedServices: snapshot.services.filter((service) => service.state === 'failed').map((service) => service.name),
    // 작업 분해 계획에 작업별 예상 시간 입력이 아직 없다 — 지어내지 않고 생략한다(buildProjectStatus가 "추정 없음"으로 보여준다)
    links: { roadmap: ROADMAP_PATH, changelog: 'CHANGELOG.md', docsIndex: DOCS_README_PATH },
  };
  return buildProjectStatus(input);
}

// ---------------------------------------------------------------------------
// 요구사항 → GitHub 이슈 발행·동기화(ADR-092). 순수 계산은 requirement-issues.ts(agent 패키지)가,
// 원격 읽기/쓰기·발행 기록은 apps/studio/lib/server/requirement-issues.ts(orchestrator)가 맡는다.
// 이 절은 세션 상태(작업 복사본·원격·토큰)를 그 orchestrator가 받는 모양으로 조립하기만 한다.
// ---------------------------------------------------------------------------

/** 발행·동기화에 쓸 원격·토큰을 찾는다. 원격이 없거나 지원하지 않는 호스트거나 토큰이 없으면 undefined(조용히 건너뛴다) */
async function requirementIssuesContext(session: Session): Promise<RequirementIssuesContext | undefined> {
  const info = await session.checkpoints.repository();
  if (!info) return undefined;
  const remote = parseRemote(info.remoteUrl);
  if (remote.kind !== 'github' && remote.kind !== 'gitea') return undefined;
  const token = await resolveRepositoryToken(remote.kind, { allowGhCli: localFolderAllowed() });
  if (!token) return undefined;
  return { root: session.project.root, remote, token, projectName: session.project.spec.name };
}

/**
 * PR을 실제로 만들 때(exportSession, pullRequest:true) 추적 이슈 본문의 표를 지금 요구사항 상태로 다시 쓴다
 * (버그 리포트: 발행 때 만든 표가 "주기적으로 갱신"된다는 문구와 달리, 그 표를 다시 쓰는 경로가 실제로는
 * 없어 발행 당시 상태로 멈춰 있었다 — PR이 추적 이슈를 가리키는데 정작 그 이슈는 낡은 채로 남았다).
 *
 * 원격·토큰이 없거나(GitHub·Gitea가 아니거나 토큰을 못 찾음), 요구사항을 저장한 적이 없거나, 아직 "이슈로
 * 발행"을 한 적이 없어 추적 이슈가 없으면 조용히 건너뛴다(이 프로젝트가 애초에 쓰지 않는 기능이다 — 경고가
 * 아니다). 그 밖의 실패(네트워크·권한 등)만 경고 문구로 돌려준다 — PR은 이미 만들어졌으므로 갱신 실패가
 * PR 만들기 결과를 뒤집지 않는다(실패해도 올리기는 끝난 것으로 본다).
 */
async function refreshTrackingIssueAfterExport(session: Session): Promise<string | undefined> {
  const ctx = await requirementIssuesContext(session).catch(() => undefined);
  if (!ctx) return undefined;
  try {
    const snapshot = await getSessionRequirements(session.snapshot.id);
    if (!snapshot.exists || snapshot.requirements.length === 0) return undefined;
    const requirements = await readSavedRequirements(session);
    const statusById = Object.fromEntries(snapshot.requirements.map((requirement) => [requirement.id, requirement.status]));
    await refreshTrackingIssueBody(ctx, requirements, statusById);
    return undefined;
  } catch (error) {
    return `요구사항 추적 이슈 본문을 갱신하지 못했습니다: ${describe(error)}`;
  }
}

/**
 * 발행된 하위 이슈마다 상태(고정 댓글·라벨)를 반영한다. 세션의 PR이 이미 병합됐으면(검증됨인 요구사항만) 이슈도 닫는다.
 * 원격·토큰이 없거나 발행된 요구사항이 없으면 조용히 건너뛴다(호출하는 쪽이 매 체크포인트마다 fire-and-forget으로 부른다).
 */
/**
 * 체크포인트 뒤 요구사항 이슈 상태를 백그라운드로 반영한다. 실패(이슈별 오류, 토큰 만료·요청 한도 같은 예외)를 버리지 않고
 * 로그와 대화 알림으로 남긴다(#813). 요청 결과에는 영향을 주지 않는다
 */
function syncRequirementIssuesInBackground(session: Session): void {
  const report = (details: string[]) => {
    const redacted = details.map((detail) => session.sandbox.redact(detail));
    console.error('[b-studio] 요구사항 이슈 상태를 반영하지 못했습니다', session.snapshot.id, redacted);
    emit(session, { type: 'notice', text: issueSyncFailureNotice(redacted), at: new Date().toISOString() });
  };
  void syncSessionRequirementIssueStatus(session.snapshot.id).then(
    (result) => {
      if (result.errors.length > 0) report(result.errors.map((entry) => `${entry.id}: ${entry.message}`));
    },
    (error: unknown) => report([describe(error)]),
  );
}

export async function syncSessionRequirementIssueStatus(id: string): Promise<RequirementSyncResult> {
  const session = requireSession(id);
  const ctx = await requirementIssuesContext(session);
  if (!ctx) return { updated: [], errors: [] };
  const snapshot = await getSessionRequirements(id);
  if (!snapshot.exists || snapshot.requirements.length === 0) return { updated: [], errors: [] };

  const info = await session.checkpoints.repository();
  const prNumber = info?.pullRequestUrl ? parsePullRequestNumber(info.pullRequestUrl) : undefined;
  const prMerged =
    prNumber !== undefined
      ? await fetchPullRequestDetail(ctx.remote, prNumber, { token: ctx.token })
          .then((pull) => pull.merged === true)
          .catch(() => false)
      : false;

  const evidences: RequirementSyncEvidence[] = snapshot.requirements.map((requirement) => ({
    id: requirement.id,
    kind: requirement.kind,
    priority: requirement.priority,
    status: requirement.status,
    checkpoints: requirement.evidence.checkpoints,
    tests: requirement.evidence.tests,
    gateChecks: requirement.evidence.gateChecks,
  }));
  return syncRequirementIssueStatus(ctx, evidences, { prMerged });
}

/**
 * 요청 문구(커밋 제목 등)가 "[R4]" 형태로 언급한 요구사항들의 참조(id·rev·발행된 이슈 번호·상태)를 모은다.
 * PR 본문의 `Closes #n`·`Implements: Rn`(exportSession)과 AI 리뷰 문맥(runReviewRound)이 함께 쓴다.
 * 실패해도(원격 없음, 요구사항 파일 없음 등) 빈 배열 — 이 기능이 꺼져 있어도 PR·리뷰 흐름은 그대로 동작해야 한다.
 */
async function implementedRequirementRefs(session: Session, requestTexts: readonly string[]): Promise<ImplementedRequirementRef[]> {
  const mentioned = extractRequirementMentions(requestTexts);
  if (mentioned.length === 0) return [];
  try {
    const snapshot = await getSessionRequirements(session.snapshot.id);
    if (!snapshot.exists) return [];
    const byId = new Map(snapshot.requirements.map((requirement) => [requirement.id, requirement]));
    return mentioned.flatMap((id): ImplementedRequirementRef[] => {
      const requirement = byId.get(id);
      if (!requirement) return [];
      return [
        { id, ...(requirement.rev !== undefined ? { rev: requirement.rev } : {}), ...(requirement.issue !== undefined ? { issue: requirement.issue } : {}), status: requirement.status },
      ];
    });
  } catch {
    return [];
  }
}

/** implementedRequirementRefs의 결과를 AI 리뷰 프롬프트에 붙일 압축 문맥(제목·시나리오)으로 바꾼다. 리뷰가 요구사항을 몰라도 그만이라 실패는 삼킨다 */
async function reviewRequirementsContext(session: Session, requestTexts: readonly string[]): Promise<string> {
  try {
    const refs = await implementedRequirementRefs(session, requestTexts);
    if (refs.length === 0) return '';
    const snapshot = await getSessionRequirements(session.snapshot.id);
    const byId = new Map(snapshot.requirements.map((requirement) => [requirement.id, requirement]));
    const entries = refs.flatMap((ref) => {
      const requirement = byId.get(ref.id);
      return requirement ? [{ id: requirement.id, title: requirement.title, scenarios: requirement.scenarios }] : [];
    });
    return buildReviewRequirementsContext(entries);
  } catch {
    return '';
  }
}

/**
 * "[R4]" 모양의 id를 "R4"(소속 요구사항)로 되접는다 — 시나리오 언급(R4.1)도 상위 요구사항을 가리킨 것으로 본다.
 */
function baseRequirementId(id: string): string {
  return id.split('.')[0]!.toUpperCase();
}

/**
 * 이 세션 커밋(세션 시작 체크포인트 이후, sessionCommits가 이미 `start..HEAD`로 좁혀 둔 범위)이 실제로 건드린
 * 요구사항 id들. 커밋 제목·본문의 "[R4]" 언급·"Implements: R4" 트레일러를 먼저 보고, 그걸로 못 찾은 요구사항도
 * 이 세션에서 바뀐 테스트 파일에 그 id를 가리키는 테스트가 있으면 후보로 더한다(버그 리포트: PR #21이 머지돼
 * R2~R20 이슈가 전부 닫힌 뒤 새로 시작한 후속 세션이 R17 하나만 커밋했는데, 요구사항 상태는 main에 남은
 * 이전 커밋 기록을 그대로 봐 19개 모두 "검증됨"으로 남아 있었다 — 이 함수가 "이번 세션이 실제로 쓴 커밋"으로
 * 범위를 좁힌다).
 */
async function sessionTouchedRequirementIds(session: Session, commits: readonly SessionCommit[]): Promise<Set<string>> {
  const ids = new Set<string>();
  for (const commit of commits) {
    const text = `${commit.subject}\n${commit.body}`;
    for (const mention of findMentionedIds(text)) ids.add(baseRequirementId(mention));
    for (const trailer of extractImplementsTrailers(text)) ids.add(baseRequirementId(trailer.id));
  }

  const changedTestFiles = [...new Set(commits.flatMap((commit) => commit.files))].filter(isLikelyTestFile);
  if (changedTestFiles.length === 0) return ids;
  try {
    const snapshot = await getSessionRequirements(session.snapshot.id);
    if (!snapshot.exists) return ids;
    const changedSet = new Set(changedTestFiles);
    const testFiles = (await scanWorkingCopyTestFiles(session.project.root)).filter((file) => changedSet.has(file.path));
    for (const requirement of snapshot.requirements) {
      if (!ids.has(requirement.id) && scanTestFilesForRequirementId(testFiles, requirement.id).length > 0) ids.add(requirement.id);
    }
  } catch {
    // 작업 복사본을 못 읽어도(세션이 사라졌거나 권한 문제) 커밋 제목·트레일러로 찾은 후보는 그대로 쓴다
  }
  return ids;
}

/** verifiedRequirementSummary가 돌려주는 값 */
interface VerifiedRequirementSummary {
  /** 지금 HEAD에서 "검증됨"이고 이번 세션 범위 안에 든 요구사항들의 참조(id·rev·이슈 번호·상태). 이슈가 없어도
   * 들어간다 — `Implements:` 절은 이슈 발행 여부와 무관하게 구현한 요구사항 전부를 적는다 */
  refs: ImplementedRequirementRef[];
  /** refs 중 이슈가 열려 있어(또는 확인하지 못해 모르는 채로) 기본으로 연결할 이슈 번호 */
  openIssues: number[];
  /** refs 중 이슈가 이미 닫혀 있는 것(머지로 자동으로 닫힌 이전 이슈 등) — 본문에서 `Closes`가 아니라 `관련:`으로만 가리킨다 */
  closedIssues: number[];
  /** 이 PR이 연결하는 이슈들이 "추적 이슈의 남은 마지막 열린 하위 이슈"인지 — 맞으면 추적 이슈도 Closes로 함께 닫는다 */
  closesTracking: boolean;
}

const EMPTY_VERIFIED_REQUIREMENT_SUMMARY: VerifiedRequirementSummary = { refs: [], openIssues: [], closedIssues: [], closesTracking: false };

/**
 * 지금 세션 HEAD의 요구사항 상태(getSessionRequirements — computeRequirementStatus가 체크포인트·테스트·게이트·
 * 문서 증거로 다시 매긴 값)에서 "검증됨 + 이번 세션 범위 안"인 것만 추린다.
 *
 * 범위는 두 가지 중 하나다: `planRequirementIds`(작업 분해 계획의 레인·요청 글이 언급한 요구사항 id, task-plans.ts의
 * planRequirementIds — 통합 세션 신호)가 하나라도 있으면 "검증됨 + 이슈 발행" 전부를 후보로 본다(ADR-110 원래
 * 규칙 — 레인을 하나로 합친 병합 커밋 하나로는 모든 요구사항이 제목에 안 남기 때문이다). 아니면 이 세션 커밋이
 * 실제로 언급·테스트한 요구사항(sessionTouchedRequirementIds)으로만 좁힌다(버그 리포트: PR #21 머지 뒤 시작한
 * 후속 세션이 R17 하나만 커밋했는데 이전에 머지돼 닫힌 R2~R20 이슈까지 그대로 다시 내세웠다).
 *
 * 이슈 번호가 있는 후보는 열림·닫힘을 확인해(ADR-107의 토큰) 열려 있거나 확인하지 못한 것만 기본으로 연결하고,
 * 이미 닫힌 것은 `관련:`으로만 가리킨다. PR 본문의 기본 연결 이슈(sessionRequirementIssueNumbers)·`Closes #n`·
 * `Implements: Rn`(pullRequestDraft)이 모두 이 함수를 쓴다. 실패해도(원격 없음, 요구사항 파일 없음 등) 빈 결과 —
 * 이 기능이 꺼져 있어도 PR 흐름은 그대로 동작해야 한다.
 */
async function verifiedRequirementSummary(
  session: Session,
  commits: readonly SessionCommit[],
  info: RepositoryInfo,
  planRequirementIds: readonly string[],
): Promise<VerifiedRequirementSummary> {
  try {
    const snapshot = await getSessionRequirements(session.snapshot.id);
    if (!snapshot.exists || snapshot.requirements.length === 0) return EMPTY_VERIFIED_REQUIREMENT_SUMMARY;

    const scopeAll = planRequirementIds.length > 0;
    const touched = scopeAll ? undefined : await sessionTouchedRequirementIds(session, commits);
    const inScope = (id: string): boolean => scopeAll || touched!.has(id);

    const refs: ImplementedRequirementRef[] = snapshot.requirements
      .filter((requirement) => requirement.status === '검증됨' && inScope(requirement.id))
      .map((requirement) => ({
        id: requirement.id,
        ...(requirement.rev !== undefined ? { rev: requirement.rev } : {}),
        ...(requirement.issue !== undefined ? { issue: requirement.issue } : {}),
        status: requirement.status,
      }));

    const withIssue = refs.filter((ref): ref is ImplementedRequirementRef & { issue: number } => ref.issue !== undefined);
    const remote = parseRemote(info.remoteUrl);
    const lookups = withIssue.length > 0 ? await lookupIssues(remote, withIssue.map((ref) => ref.issue), await repositoryPullRequestToken(remote)) : [];
    const stateByIssue = new Map(lookups.map((entry) => [entry.issue, entry.lookup]));
    const openIssues: number[] = [];
    const closedIssues: number[] = [];
    for (const ref of withIssue) {
      // 확인하지 못했으면(토큰 없음 등) 모르는 채로 열려 있다고 보고 그대로 연결한다 — 올리기 전 점검표가
      // 따로 "확인할 수 없습니다"로 보여준다
      const lookup = stateByIssue.get(ref.issue);
      (lookup?.ok && lookup.state === 'closed' ? closedIssues : openIssues).push(ref.issue);
    }

    // 추적 이슈: 이 PR이 연결하는 이슈들이 "남은 마지막 열린 하위 이슈"면 함께 닫는다. 범위를 좁히지 않은(scopeAll)
    // 통합 세션이고 요구사항이 전부 검증됐으며, 그중 이미 닫혀 있던 이슈(이 PR이 닫는 게 아닌 것)가 없을 때만
    // 그렇다고 본다(ADR-110의 "전부 검증됨" 규칙을 이슈의 실제 열림 상태로 다시 평가한다)
    const closesTracking = scopeAll && snapshot.requirements.every((requirement) => requirement.status === '검증됨') && closedIssues.length === 0;

    return { refs, openIssues, closedIssues, closesTracking };
  } catch {
    return EMPTY_VERIFIED_REQUIREMENT_SUMMARY;
  }
}

/**
 * 이 세션 HEAD에서 검증됨이고(이번 세션 범위 안이고) 이슈가 열려 있는 요구사항들의 이슈 번호(중복 없이). 올리기
 * (export) 미리보기·생성 라우트가 사람이 이슈 번호를 입력하지 않았을 때 기본값으로 쓴다(ADR-092) — 그래야 PR
 * 본문에 그 요구사항들의 `Closes #n`이 자동으로 실린다. 실패해도(원격 없음 등) 빈 배열.
 */
export async function sessionRequirementIssueNumbers(id: string, planRequirementIds: readonly string[] = []): Promise<number[]> {
  const session = requireSession(id);
  const info = await session.checkpoints.repository();
  if (!info) return [];
  const commits = await session.checkpoints.sessionCommits();
  const { openIssues } = await verifiedRequirementSummary(session, commits, info, planRequirementIds);
  return [...new Set(openIssues)];
}

const GATE_REPORT_COLLECT_TIMEOUT_MS = 15_000;

type ManagedSpec = LoadedProject['managed'][number][1];

/**
 * 서비스의 `includes`(studio.yaml, ADR-139)가 가리키는 서비스 폴더 밖 경로를 컨테이너 안 절대 경로로 바꾼다.
 * 모든 서비스 컨테이너가 프로젝트 루트 전체를 `/workspace`에 마운트하므로(ADR-088) 서비스 자신의 working_dir과
 * 무관하게 이 경로로 항상 닿는다. Gradle 멀티 모듈 빌드에서 `-p <서비스 폴더> test`가 이 경로의 서브프로젝트
 * 테스트도 함께 돌리지만 보고서는 그 서브프로젝트 자신의 build 밑에 남는다(도그푸딩 마찰 135) — buildTestRunPlan의
 * extraReportRoots로 넘겨 같이 모은다
 */
function extraReportRootsFor(spec: ManagedSpec): string[] {
  return reportRootsForIncludes(spec.includes, CONTAINER_WORKSPACE_ROOT);
}

/** test-discovery.ts의 결과에 framework를 함께 붙인 행. attachResults는 구조적으로 호환되는 TestRow만 보고 돌려주므로, 돌아온 값도 이 모양 그대로다(as로 되돌린다) */
interface ServiceTestRow extends TestRow {
  framework: TestFramework;
}

export interface TestRowView {
  file: string;
  framework: TestFramework;
  suitePath: string[];
  name: string;
  displayName: string;
  line: number;
  skipped: boolean;
  requirementIds: string[];
  status: 'pass' | 'fail' | 'skip' | 'not-run';
  durationMs?: number;
  failureMessage?: string;
  stack?: string[];
  /** 실패한 테스트에서만 있다. "이 테스트 고쳐 줘" 버튼이 그대로 채운다 */
  fixPrefill?: string;
  /** test-discovery.ts가 정적으로 찾은 실행 환경 조건부 표시(다그푸딩 마찰 152). status가 'not-run'일 때 "왜 실행
   * 기록이 없는지" 추정 사유로 쓴다 — 상태 자체를 바꾸지 않는다. 없으면 없다 */
  envConditionalReasons?: string[];
}

export interface TestServiceView {
  service: string;
  template: string;
  /** 지금 이 서비스에서 테스트가 도는 중인지 */
  running: boolean;
  /**
   * 지금 테스트를 돌릴 수 있는지(false면 실행 버튼을 숨기고 이유를 error에 남긴다). 테스트 실행기를 못
   * 알아냈을 때뿐 아니라, 서비스가 꺼져 있어 사이드카의 마지막 실행 결과만 보여 주는 동안도 false다(58번 버그)
   */
  supported: boolean;
  /** 사람이 읽는 실행기 이름(예: "Gradle (JUnit)") */
  runner?: string;
  counts: { pass: number; fail: number; skip: number; notRun: number };
  lastRunAt?: string;
  lastRunSource?: 'run' | 'gate';
  /**
   * 이 실행 시점의 체크포인트(HEAD) SHA. "올리기 전 점검"의 테스트 항목·요구사항 증거가 지금 체크포인트와
   * 같은지 비교하는 값이다(buildChecklistTestEvidence·buildRequirementTestRunEvidence). 체크포인트가 없던
   * 세션에서 돈 실행이면 undefined
   */
  lastRunSha?: string;
  error?: string;
  /**
   * 뭔가 잘못됐다는 뜻은 아니지만 알아 둘 만한 안내(예: 서비스가 아직 뜨는 중이라 마지막 실행 결과만 보여 줌).
   * error와 달리 화면이 경고색으로 그리지 않는다(58번 버그)
   */
  notice?: string;
  rows: TestRowView[];
}

export interface RequirementWithoutTest {
  id: string;
  title: string;
  /** "테스트 추가" 버튼이 채우는 글 */
  prefill: string;
}

export interface TestsSnapshot {
  services: TestServiceView[];
  requirementsWithoutTests: RequirementWithoutTest[];
}

/** 서비스 폴더 안에서 테스트 파일을 찾아 케이스를 뽑는다. 파일 IO만 하고 판정은 하지 않는다(순수 함수는 test-discovery.ts에 있다) */
async function discoverServiceTestRows(session: Session, spec: ManagedSpec): Promise<ServiceTestRow[]> {
  // includes(studio.yaml, ADR-139)가 가리키는 서비스 폴더 밖 경로도 함께 훑는다 — 그 경로의 테스트 보고서는
  // 이미 모아 왔지만(extraReportRootsFor), 발견 단계가 그 경로를 몰라 모아 온 결과를 어느 행에도 못 붙이고
  // 조용히 버렸다(다그푸딩 마찰 140, attachResults는 발견한 행에만 결과를 붙인다)
  const files = await walkServiceAndIncludedTestFiles(session.project.root, spec.path, spec.includes ?? []);
  const rows: ServiceTestRow[] = [];
  for (const file of files) {
    const discovered = discoverTestsInFile(file.path, file.content);
    if (!discovered) continue;
    for (const row of flattenDiscoveredFile(discovered)) rows.push({ ...row, framework: discovered.framework });
  }
  return rows;
}

/** 서비스 폴더의 힌트(템플릿, package.json, pom.xml)로 테스트 실행기를 고른다 */
async function detectServiceRunner(session: Session, spec: ManagedSpec): Promise<Runner | undefined> {
  const [packageJson, hasPomXml] = await Promise.all([
    readServicePackageJson(session.project.root, spec.path),
    serviceHasPomXml(session.project.root, spec.path),
  ]);
  return detectRunner({ template: spec.template, hasPomXml, packageJson });
}

// ---------------------------------------------------------------------------
// 테스트 결과 사이드카(.git/b-studio/test-results.json, 다그푸딩 불편 55): testResults는 지금까지 세션 메모리에만
// 있어 스튜디오 서버가 재시작하면 통째로 사라졌다 — 체크포인트 sha가 같아 "올리기 전 점검"·요구사항 증거로 치던
// 실행 결과까지 전부 "재확인 필요"로 되돌아갔다. requirements-draft.json(ADR-097 개정)과 같은 자리(.git/ 아래라
// 커밋에도, 에이전트 도구에도, 체크포인트 되돌리기에도 걸리지 않는다)에 서비스별 마지막 실행을 남겨 서버가
// 다시 떠도 이어서 보이게 한다. 복원한 실행이 지금 체크포인트와 다른 sha면(testRunMatchesHead) 증거로는 치지
// 않지만 "테스트" 탭에는 그대로 보인다 — 화면이 이미 lastRunSha로만 증거 여부를 가리고 행 자체는 항상 보여주므로
// 따로 "이전 실행" 표시를 덧붙이지 않는다.
// ---------------------------------------------------------------------------

const TEST_RESULTS_FILE = path.join('.git', 'b-studio', 'test-results.json');

interface PersistedTestResults {
  version: 1;
  savedAt: string;
  results: Record<string, StoredTestRun>;
}

function testResultsFile(session: Session): string {
  return path.join(stateDirOf(session.snapshot), TEST_RESULTS_FILE);
}

/** 사이드카 파일을 읽는다. 없거나(아직 돈 테스트가 없음) 읽을 수 없으면(깨진 파일 등) 조용히 무시하고 undefined */
async function readTestResultsFile(session: Session): Promise<Record<string, StoredTestRun> | undefined> {
  let raw: string;
  try {
    raw = await readFile(testResultsFile(session), 'utf8');
  } catch {
    return undefined; // 파일이 없다 — 아직 테스트를 돈 적이 없는 세션의 정상 상태
  }
  try {
    const parsed = JSON.parse(raw) as PersistedTestResults;
    if (parsed?.version !== 1 || typeof parsed.results !== 'object' || parsed.results === null) throw new Error('알 수 없는 형식');
    return parsed.results;
  } catch (error) {
    console.error(`[b-studio] 세션 ${session.snapshot.id}의 테스트 결과 파일이 깨져 있어 무시합니다`, error);
    return undefined;
  }
}

/** 지금 메모리의 testResults를 사이드카 파일에 남긴다(requirements-draft.json과 같은 임시 파일 + rename 방식) */
async function writeTestResultsFile(session: Session): Promise<void> {
  const data: PersistedTestResults = {
    version: 1,
    savedAt: new Date().toISOString(),
    results: Object.fromEntries(session.testResults ?? new Map()),
  };
  // 폴더를 만들고 호출마다 다른 임시 파일에 쓴 뒤 이름을 바꾼다(Rust). 같은 이름이면 겹쳐 쓰는 두 저장이 서로의 임시 파일을 지우고 rename이 ENOENT로 깨진다
  await writeSidecar(testResultsFile(session), JSON.stringify(data, null, 2));
}

/** 실행이 끝난 뒤 사이드카에 남긴다. 남기지 못해도(디스크 문제 등) 방금 돈 실행 자체는 그대로 쓸 수 있어야 하므로 던지지 않는다 */
async function persistTestResults(session: Session): Promise<void> {
  await writeTestResultsFile(session).catch((error: unknown) => {
    console.error(`[b-studio] 세션 ${session.snapshot.id}의 테스트 결과를 남기지 못했습니다`, error);
  });
}

/**
 * testResults를 처음 찾을 때 사이드카 파일에서 복원한다("테스트" 탭을 열 때·테스트를 돌릴 때 모두 거친다).
 * 이미 메모리에 있으면(이번 프로세스에서 이미 돌렸거나 이미 복원했음) 다시 읽지 않는다. 동시에 여러 서비스를
 * 조회해도(Promise.all) session.testResultsLoadPromise를 공유해 파일을 한 번만 읽는다.
 */
function ensureTestResultsLoaded(session: Session): Promise<void> {
  session.testResultsLoadPromise ??= (async () => {
    if (session.testResults) return;
    const restored = await readTestResultsFile(session);
    if (restored) session.testResults = new Map(Object.entries(restored));
  })();
  return session.testResultsLoadPromise;
}

function testRowStatus(row: ServiceTestRow): TestRowView['status'] {
  return row.result?.status ?? 'not-run';
}

function toTestRowView(row: ServiceTestRow): TestRowView {
  const status = testRowStatus(row);
  return {
    file: row.file,
    framework: row.framework,
    suitePath: row.suitePath,
    name: row.name,
    displayName: row.displayName,
    line: row.line,
    skipped: row.skipped || row.suiteSkipped,
    requirementIds: row.requirementIds,
    status,
    ...(row.result?.durationMs !== undefined ? { durationMs: row.result.durationMs } : {}),
    ...(row.result?.failureMessage ? { failureMessage: row.result.failureMessage } : {}),
    ...(row.result?.stack ? { stack: row.result.stack } : {}),
    ...(status === 'fail' ? { fixPrefill: buildFixTestPrefill(row) } : {}),
    ...(row.envConditionalReasons?.length ? { envConditionalReasons: row.envConditionalReasons } : {}),
  };
}

/** stored.runner(gradle·maven·vitest·jest·pytest)를 화면 행의 framework로 옮긴다. 화면은 이 값을 그리지 않아(타입에만 있다) 몰라도 안전하다 */
function runnerFramework(runner: Runner | undefined): TestFramework {
  switch (runner) {
    case 'vitest':
      return 'vitest';
    case 'jest':
      return 'jest';
    case 'pytest':
      return 'pytest';
    case 'gradle':
    case 'maven':
    default:
      return 'junit';
  }
}

/**
 * 서비스가 꺼져 있어도(재시작 직후 샌드박스가 뜨는 중 등) 사이드카(test-results.json)에 남은 마지막 실행
 * 보고서만으로 행을 만든다(58번 버그). 소스 파일을 다시 읽어 발견한 행(discoverServiceTestRows)과 붙이지
 * 않고, 보고서가 담은 케이스를 그대로 한 행씩 삼는다 — file·line은 보고서에 없어 비워 두고, suitePath는 보고서가
 * 묶음 제목(Jest/Vitest의 ancestorTitles)을 담았을 때만 채운다. 요구사항 id는 발견 단계(test-discovery.ts)와 같은
 * 방식(extractRequirementIdsWithSuites: 묶음 제목 + 케이스 이름)으로 뽑아,
 * 서비스가 떠야만 나오던 요구사항 증거가 재시작 직후에도 끊기지 않게 한다
 */
function storedCaseToRow(testCase: ParsedTestCase, framework: TestFramework): ServiceTestRow {
  return {
    file: testCase.classOrFile,
    framework,
    suitePath: testCase.suitePath ?? [],
    suiteSkipped: false,
    name: testCase.name,
    displayName: testCase.name,
    line: 0,
    skipped: testCase.result.status === 'skip',
    requirementIds: extractRequirementIdsWithSuites(testCase.suitePath, testCase.name),
    result: testCase.result,
  };
}

async function buildTestServiceView(session: Session, serviceName: string): Promise<TestServiceView> {
  const entry = session.project.managed.find(([name]) => name === serviceName);
  const template = entry?.[1].template ?? '';
  const running = false; // 테스트를 직접 돌리던 코드(웹 화면의 "테스트" 탭)는 지웠다 — 도는 테스트는 없다
  const serviceState = session.snapshot.services.find((candidate) => candidate.name === serviceName);
  if (!entry || serviceState?.state !== 'ready') {
    // 서비스는 꺼져 있지만 사이드카에 이 서비스의 마지막 실행 결과가 남아 있으면, 빈 행으로 되돌리지 않고
    // 그 결과를 그대로 보여준다 — 그래야 서버 재시작 직후(샌드박스가 뜨는 몇 분 동안) 이미 검증된 요구사항이
    // "재확인 필요"로 잠깐 되돌아가지 않는다. 테스트를 다시 도는 것은 여전히 서비스가 떠야만 할 수 있다(supported: false)
    await ensureTestResultsLoaded(session);
    const stored = entry && session.testResults?.get(serviceName);
    if (stored) {
      const rows = stored.run.cases.map((testCase) => storedCaseToRow(testCase, runnerFramework(stored.runner)));
      return {
        service: serviceName,
        template,
        running: false,
        supported: false,
        counts: countByStatus(rows),
        lastRunAt: stored.at,
        lastRunSource: stored.source,
        ...(stored.sha !== undefined ? { lastRunSha: stored.sha } : {}),
        // 마지막 실행 자체가 실패했으면(컴파일 오류 등) 그 이유를 먼저 보여준다 — "꺼져 있다"는 안내보다 더 급하다
        ...(stored.error ? { error: stored.error } : { notice: storedResultNotice(serviceState?.state) }),
        rows: rows.map(toTestRowView),
      };
    }
    return {
      service: serviceName,
      template,
      running,
      supported: false,
      counts: { pass: 0, fail: 0, skip: 0, notRun: 0 },
      rows: [],
      error: serviceNotReadyMessage(serviceState?.state),
    };
  }

  const [rawRows, runner] = await Promise.all([discoverServiceTestRows(session, entry[1]), detectServiceRunner(session, entry[1]), ensureTestResultsLoaded(session)]);
  const stored = session.testResults?.get(serviceName);
  // attachResults는 TestRow[]를 돌려주지만 spread로 원래 값(framework 포함)을 그대로 옮기므로 형태를 되돌려도 안전하다
  const attached = (stored ? attachResults(rawRows, stored.run) : rawRows) as ServiceTestRow[];
  return {
    service: serviceName,
    template,
    running,
    supported: runner !== undefined,
    ...(runner ? { runner: runnerLabel(runner) } : {}),
    counts: countByStatus(attached),
    ...(stored ? { lastRunAt: stored.at, lastRunSource: stored.source, ...(stored.sha !== undefined ? { lastRunSha: stored.sha } : {}) } : {}),
    ...(!runner ? { error: '이 서비스의 테스트 실행기를 알아내지 못했습니다(vitest·jest devDependency나 pom.xml/build.gradle을 확인하세요)' } : stored?.error ? { error: stored.error } : {}),
    rows: attached.map(toTestRowView),
  };
}

/** docs/requirements.md에는 있지만 어느 서비스 테스트 이름에도 id가 나타나지 않는 요구사항 */
async function requirementsWithoutTests(session: Session, services: readonly TestServiceView[]): Promise<RequirementWithoutTest[]> {
  const raw = await readTrustedRequirementsDocument(session);
  if (!raw) return [];
  const { requirements } = parseRequirementsMarkdown(raw);
  if (requirements.length === 0) return [];
  const covered = new Set<string>();
  for (const service of services) for (const row of service.rows) for (const id of row.requirementIds) covered.add(id);
  return requirements
    .filter((requirement) => !covered.has(requirement.id))
    .map((requirement) => ({ id: requirement.id, title: requirement.title, prefill: buildAddTestPrefill(requirement) }));
}

/** "테스트" 탭이 연다: 서비스마다 테스트를 찾고 마지막으로 저장해 둔 결과를 이어 붙인다 */
export async function getSessionTests(id: string): Promise<TestsSnapshot> {
  const session = requireSession(id);
  const services = await Promise.all(session.project.managed.map(([name]) => buildTestServiceView(session, name)));
  return { services, requirementsWithoutTests: await requirementsWithoutTests(session, services) };
}

// ---------------------------------------------------------------------------
// 테스트 탭 실행을 체크포인트 증거로 쓰기(버그 리포트): 게이트가 test 단계를 돌리지 않았어도, 사람이 "테스트" 탭에서
// 지금 체크포인트(HEAD)에서 직접 돌린 결과는 "올리기 전 점검"의 테스트 항목과 요구사항 증거로 센다. 그 사이 커밋하지
// 않은 변경이 있으면(코드가 바뀌었을 수 있다) 믿지 않는다. 순수 함수라 session을 몰라도 TestServiceView만으로 테스트한다.
// ---------------------------------------------------------------------------

/** 서비스의 마지막 실행이 지금 체크포인트(HEAD)에서 돈 것이고, 그 뒤로 커밋하지 않은 변경이 없는지 */
function testRunMatchesHead(service: Pick<TestServiceView, 'lastRunSha'>, headSha: string | undefined, pendingFilesCount: number): boolean {
  return headSha !== undefined && pendingFilesCount === 0 && service.lastRunSha === headSha;
}

/** "올리기 전 점검"의 테스트 항목(submission-checklist.ts checkTests)이 쓸 체크포인트 증거 목록을 만든다 */
export function buildChecklistTestEvidence(services: readonly TestServiceView[], headSha: string | undefined, pendingFilesCount: number): ChecklistTestEvidence[] {
  return services.map((service) => ({
    service: service.service,
    matchesHead: testRunMatchesHead(service, headSha, pendingFilesCount),
    counts: service.counts,
    ...(service.lastRunAt !== undefined ? { at: service.lastRunAt } : {}),
  }));
}

/**
 * 요구사항 하나의 테스트 탭 증거(RequirementEvidence.testRun, @jangseung/agent). 지금 체크포인트에서 돈 실행
 * 중에서 이 요구사항 id가 붙은 행만 모아 통과·실패 수를 센다. 하나도 없으면(테스트가 없거나 실행한 적이
 * 없거나 체크포인트가 다르면) undefined — computeRequirementStatus가 "증거 없음"으로 받아들인다.
 */
export function buildRequirementTestRunEvidence(
  services: readonly TestServiceView[],
  requirementId: string,
  head: { sha: string; shortSha: string } | undefined,
  pendingFilesCount: number,
): TestRunEvidence | undefined {
  if (!head) return undefined;
  let passed = 0;
  let failed = 0;
  let at: string | undefined;
  for (const service of services) {
    if (!testRunMatchesHead(service, head.sha, pendingFilesCount)) continue;
    for (const row of service.rows) {
      // 시나리오 id(R14.1)만 단 테스트도 부모(R14)의 근거다(ADR-155). 행 하나는 여러 id를 달아도 이 요구사항에 한 번만 센다
      if (!row.requirementIds.some((id) => id === requirementId || id.startsWith(`${requirementId}.`))) continue;
      if (row.status === 'pass') passed++;
      else if (row.status === 'fail') failed++;
    }
    if (service.lastRunAt !== undefined && (at === undefined || service.lastRunAt > at)) at = service.lastRunAt;
  }
  if (passed === 0 && failed === 0) return undefined;
  return { at: at ?? new Date().toISOString(), sha: head.sha, shortSha: head.shortSha, passed, failed };
}

/**
 * 추적 매트릭스의 테스트 열(MatrixTestRunRow, @jangseung/agent)이 쓸, 지금 체크포인트에서 돈 테스트 탭 실행 결과를
 * 테스트 하나하나 단위로 펼친 목록. buildRequirementTestRunEvidence와 같은 "지금 체크포인트와 맞는 실행만 증거로
 * 친다" 규칙(testRunMatchesHead)을 쓰되, 집계한 통과·실패 수가 아니라 테스트 한 줄 한 줄의 결과를 그대로 남긴다 —
 * 매트릭스는 "이 테스트가 통과했는지 실패했는지"를 보여줘야 하지, 요구사항 전체의 통과 개수만으로는 부족하다.
 * 한 테스트 이름에 여러 id(예: "R1과 R2를 함께 확인한다")가 붙어 있으면 id마다 한 행씩 낸다.
 */
export function buildMatrixTestRunRows(
  services: readonly TestServiceView[],
  head: { sha: string; shortSha: string } | undefined,
  pendingFilesCount: number,
): MatrixTestRunRow[] {
  if (!head) return [];
  const rows: MatrixTestRunRow[] = [];
  for (const service of services) {
    if (!testRunMatchesHead(service, head.sha, pendingFilesCount)) continue;
    const at = service.lastRunAt ?? new Date().toISOString();
    for (const row of service.rows) {
      const reason = row.envConditionalReasons?.length ? row.envConditionalReasons.join('·') : undefined;
      for (const id of row.requirementIds) {
        rows.push({ id, file: row.file, name: row.displayName, status: row.status, at, sha: head.sha, shortSha: head.shortSha, ...(reason ? { reason } : {}) });
      }
    }
  }
  return rows;
}

function markTestsChanged(session: Session): void {
  const revision = (session.snapshot.testsRevision ?? 0) + 1;
  session.snapshot.testsRevision = revision;
  session.snapshot.testsRunning = [];
  emit(session, { type: 'tests_changed', revision, running: [] });
}

/** 컨테이너 안에서 명령을 돌려 보고서 글자를 모으고 파싱한다. 실패해도(취소 포함) 던지지 않고 결과만 돌려준다 */
async function collectParsedRun(
  session: Session,
  serviceName: string,
  plan: ReturnType<typeof buildTestRunPlan>,
  signal: AbortSignal,
): Promise<ParsedTestRun> {
  const collected = await session.sandbox.exec(serviceName, plan.collect, { signal }).catch(() => undefined);
  if (!collected) return { cases: [] };
  const reportText = splitCollectedReports(collected.stdout)
    .map((part) => part.content)
    .join('\n\n');
  if (!reportText.trim()) return { cases: [] };
  return plan.format === 'junit-xml' ? parseJUnitXml(reportText) : parseJestLikeJson(reportText);
}

/** 서비스 폴더에 빌드 도구 래퍼(gradlew·mvnw)가 있는지. 없으면 테스트도 이미지의 gradle·mvn으로 돌린다 */
async function hasBuildWrapper(session: Session, servicePath: string, runner: string): Promise<boolean> {
  const name = runner === 'gradle' ? 'gradlew' : runner === 'maven' ? 'mvnw' : undefined;
  if (!name) return true;
  return stat(path.join(session.project.root, servicePath, name)).then(() => true, () => false);
}

/**
 * 보고서를 하나도 못 찾았을 때(다그푸딩 마찰 140) 사이드카에 남길 안내를 만든다. 흔한 원인은 workflow.tests의
 * 명령이 studio.yaml 자동 감지가 쓰는 사용자 자신의 npm/yarn/pnpm 스크립트(ADR-133, watch 모드로 끝나지 않을
 * 위험 때문에 b-studio가 임의로 --reporter=json 같은 플래그를 덧붙이지 않는다)라서, buildTestRunPlan이 기대하는
 * 고정 보고서 경로(Vitest/Jest의 JEST_LIKE_REPORT_PATH)에 아무것도 남지 않는 경우다. 조용히 넘기면(예전 동작)
 * 이 서비스는 test-results.json에 영영 나타나지 않고, 그 서비스가 유일한 증거인 요구사항은 "통과했는데 왜
 * 검증 안 됐는지" 알 길이 없다. 이전 기록이 없거나 이미 이 안내를 보여주고 있을 때만 돌려준다(성공한 기록을
 * 덮어쓰지 않는다 — 그 결과는 여전히 "이전 실행"으로 테스트 탭에 남는다, undefined면 아무것도 바꾸지 않는다).
 */
export function gateReportNotFoundEntry(previous: StoredTestRun | undefined, runner: Runner, sha: string | undefined, now: string = new Date().toISOString()): StoredTestRun | undefined {
  if (previous && previous.error === undefined) return undefined;
  return {
    at: now,
    source: 'gate',
    runner,
    run: { cases: [] },
    sha,
    error: `게이트가 돌린 테스트 명령의 보고서를 찾지 못했습니다(${runnerLabel(runner)}가 기대하는 경로에 아무것도 남지 않았습니다) — workflow.tests의 명령이 JSON/XML 보고서를 남기는지 확인하세요(Vitest/Jest는 사용자 스크립트가 --reporter=json --outputFile을 쓰지 않으면 jangseung이 찾는 자리에 남지 않습니다)`,
  };
}

/**
 * 게이트가 남긴 테스트 보고서를 모아 verifiedSha(게이트를 통과해 방금 남긴 체크포인트)의 증거로 저장한다.
 * 수거가 끝나기 전에 체크포인트가 더 생겨도 그 새 체크포인트에 묶이지 않는다.
 *
 * 모으는 서비스는 이번 게이트의 `checks`에서 test 체크가 (그 서비스의 선언된 항목 전부) 통과한 곳뿐이다(ADR-153).
 * 에이전트가 실행 도중 돌린 부분 테스트나 이전 실행이 남긴 보고서가 새 체크포인트의 근거로 올라가면 안 되기 때문이다.
 * 모으지 않은 서비스의 저장된 기록은 지우지도, 새 sha로 옮기지도 않는다 — 옛 sha 그대로 "이전 실행"으로 남아 근거에서 닫힌다
 */
export async function collectGateTestReports(
  session: Session,
  verifiedSha: string | undefined,
  checks: readonly WorkflowCheck[],
  gateTests: readonly DeclaredGateTest[],
): Promise<void> {
  if (session.snapshot.status !== 'ready') return;
  // 체크 이름을 서비스에 짝짓는 선언은 게이트가 실제로 쓴 것(gateTests)이어야 한다. 지금의 session.project는 이번 실행이
  // 고친 studio.yaml로 이미 바뀌었을 수 있어, 그것으로 짝지으면 게이트가 돌리지 않은 서비스가 근거를 얻는다
  const passedServices = servicesWithPassedGateTests(gateTests, checks);
  if (passedServices.size === 0) return;
  await ensureTestResultsLoaded(session);
  let changed = false;
  for (const [name, spec] of session.project.managed) {
    if (!passedServices.has(name)) continue;
    const serviceState = session.snapshot.services.find((candidate) => candidate.name === name);
    if (serviceState?.state !== 'ready') continue;
    const runner = await detectServiceRunner(session, spec);
    if (!runner) continue;
    const plan = buildTestRunPlan(runner, undefined, {
      wrapper: await hasBuildWrapper(session, spec.path, runner),
      extraReportRoots: extraReportRootsFor(spec),
    });
    const run = await collectParsedRun(session, name, plan, AbortSignal.timeout(GATE_REPORT_COLLECT_TIMEOUT_MS));
    session.testResults ??= new Map();
    if (run.cases.length === 0) {
      const entry = gateReportNotFoundEntry(session.testResults.get(name), runner, verifiedSha);
      if (entry) {
        session.testResults.set(name, entry);
        changed = true;
      }
      continue;
    }
    session.testResults.set(name, { at: new Date().toISOString(), source: 'gate', runner, run, sha: verifiedSha });
    changed = true;
  }
  if (changed) {
    await persistTestResults(session);
    markTestsChanged(session);
  }
}

function onServiceStatus(session: Session, event: ServiceStatusEvent): void {
  const service = session.snapshot.services.find((candidate) => candidate.name === event.service);
  if (!service) return;

  switch (event.phase) {
    case 'starting':
      Object.assign(service, { state: 'starting', detail: undefined });
      break;
    case 'probing': {
      const detail = event.probe.error ?? `HTTP ${event.probe.status}`;
      // 같은 결과가 1초마다 반복되므로 바뀔 때만 알린다
      if (service.state === 'probing' && service.detail === detail) return;
      Object.assign(service, { state: 'probing', detail });
      break;
    }
    case 'ready':
      Object.assign(service, { state: 'ready', url: event.endpoint.url, previewUrl: previewUrlFor(session, service.name), detail: undefined });
      // 재시작한 컨테이너는 기존 로그 구독에 잡히지 않으므로 다시 붙는다
      if (session.snapshot.status === 'ready') followLogs(session, 20);
      break;
    case 'failed':
      Object.assign(service, { state: 'failed', detail: event.reason });
      break;
    case 'off':
      // 서비스 선택(ADR-083)에서 꺼 둔 서비스. 실패가 아니므로 url을 지워 미리보기가 "꺼 둔 서비스" 안내로 바뀌게 한다
      Object.assign(service, { state: 'off', url: undefined, previewUrl: undefined, detail: undefined });
      break;
  }
  emit(session, { type: 'service', service: service.name, state: service.state, url: service.url, previewUrl: service.previewUrl, detail: service.detail });
}

/**
 * 상태가 바뀐 것을 `snapshot`(거울)에 옮기고 `status` 이벤트를 낸다. `snapshot.status`·`error`는 여기서만 쓴다(값은 Rust 수명 코어가 정한다, ADR-205).
 * `ready`가 되면 로그·사용량·파일 감시를 켠다
 */
function applyStatus(session: Session, change: StatusChange): void {
  const { status, error } = change;
  session.snapshot.status = status;
  session.snapshot.error = error;
  if (status !== 'starting') delete session.bootingSince;
  emit(session, { type: 'status', status, error });
  if (status === 'ready') {
    // 세션 중에 선언된 시크릿(이어받기 전 체크포인트가 선언한 것 포함)을 가림에 더한다(#1879). 던지지 않는다
    void refreshSessionSecrets(session);
    followLogs(session, 100);
    watchUsage(session);
    watchFiles(session);
  }
}

/** 세션 맵에 넣은 세션을 레지스트리에도 올린다(폴더 점유·이어받기 판정이 상태를 읽는다) */
function registerSession(session: Session): void {
  registry.register(session.snapshot.id, session.life, session.snapshot.workspace === 'local', session.snapshot.workDir);
}

/** 서비스 안에서 명령이 만든 파일처럼 에이전트 도구를 거치지 않은 변경도 코드 화면이 다시 불러오게 한다 */
function watchFiles(session: Session): void {
  if (session.fileWatcher) return;
  try {
    session.fileWatcher = watchProjectFiles(session.project.root, (files, renamed) => {
      if (session.stop.signal.aborted) return;
      // studio.yaml이 바뀌었으면 시크릿 선언을 다시 읽어 가림에 더한다(#1879). 던지지 않는다
      if (files.includes(SPEC_FILE)) void refreshSessionSecretsIfSpecChanged(session);
      session.snapshot.fileRevision = (session.snapshot.fileRevision ?? 0) + 1;
      emit(session, { type: 'files_changed', revision: session.snapshot.fileRevision });
      if (session.snapshot.workspace === 'local') relayChanges(session, renamed);
    });
  } catch (error) {
    // 감시하지 못해도 에이전트 쓰기와 요청 완료 때는 코드 화면이 계속 다시 불러온다
    console.error('[b-studio] 파일 변경을 감시하지 못했습니다', error);
  }
}

/** 옮겼다 되돌린 폴더의 변경 알림이 돌아오는 동안 같은 폴더를 다시 옮기지 않는다 */
const RELAY_ECHO_MS = 5_000;

/**
 * 내 폴더에서 IDE로 만들거나 지운 파일과 폴더를 서비스의 개발 서버가 알아채게 한다(트러블슈팅 29).
 * 요청·되돌리기·가져오기를 처리하는 중에는 검증 게이트의 반영 확인과 재시작에 끼어들지 않도록 건너뛴다. 그때는 게이트가 서비스를 다시 띄워 반영한다
 */
function relayChanges(session: Session, renamed: string[]): void {
  const { sandbox, snapshot } = session;
  if (!sandbox.relayChanges || session.life.claims.busy || snapshot.status !== 'ready' || renamed.length === 0) return;
  const now = Date.now();
  for (const [file, at] of session.relayed) if (now - at > RELAY_ECHO_MS) session.relayed.delete(file);
  const changes = renamed.flatMap((file): FileChange[] => {
    if (session.relayed.has(file)) return [];
    const info = statSync(path.join(session.project.root, file), { throwIfNoEntry: false });
    return [{ file, kind: info === undefined ? 'deleted' : info.isDirectory() ? 'directory' : 'file' }];
  });
  if (changes.length === 0) return;
  for (const change of changes) if (change.kind === 'directory') session.relayed.set(change.file, now);

  session.relaying = session.relaying
    .then(async () => {
      const relayed = await sandbox.relayChanges!(changes, { signal: session.stop.signal });
      const at = new Date().toISOString();
      for (const [service, paths] of Map.groupBy(relayed, (entry) => entry.service)) {
        emit(session, { type: 'log', service, text: `[jangseung] 폴더에서 만들거나 지운 경로를 개발 서버에 알렸습니다: ${paths.map((entry) => entry.file).join(', ')}`, at });
      }
    })
    .catch((error: unknown) => {
      if (!session.stop.signal.aborted) console.error('[b-studio] 폴더의 변경을 서비스에 알리지 못했습니다', error);
    });
}

/** 샌드박스가 준비되면 컨테이너별 자원 사용량을 주기적으로 잰다. 실패하면 다음 주기에 다시 잰다 */
function watchUsage(session: Session): void {
  if (session.usageTimer) return;
  let measuring = false;
  // 측정 결과로 샌드박스에 닿는지도 함께 본다. "준비됨"으로 남아 있는데 도커가 끊겼거나 컨테이너가 사라진 것을 화면에 알린다
  let link = newSandboxLinkTracker();
  // 새로 재기 시작한다. 앞선 샌드박스에서 남은 연결 상태(중지 전에 "컨테이너 없음"이었던 것 등)를 들고 가지 않는다
  if (session.snapshot.sandboxLink) {
    delete session.snapshot.sandboxLink;
    emit(session, { type: 'sandbox_link' });
  }
  const observe = (probe: SandboxProbe) => {
    const before = link.link;
    link = advanceSandboxLink(link, probe, new Date().toISOString(), session.snapshot.status === 'ready');
    if (sameSandboxLink(before, link.link)) return;
    if (link.link) session.snapshot.sandboxLink = link.link;
    else delete session.snapshot.sandboxLink;
    emit(session, { type: 'sandbox_link', ...(link.link ? { link: link.link } : {}) });
  };
  const measure = async () => {
    if (measuring || session.stop.signal.aborted) return;
    measuring = true;
    try {
      const usage = { at: new Date().toISOString(), services: await session.sandbox.stats() };
      session.snapshot.usage = usage;
      emit(session, { type: 'usage', ...usage });
      observe({ ok: true, containers: usage.services.length });
    } catch (error) {
      // 재시작 중이면 컨테이너가 잠깐 없을 수 있다. 한 번으로는 상태를 바꾸지 않는다(sandbox-link.ts)
      if (!session.stop.signal.aborted) observe({ ok: false, reason: session.sandbox.redact(error instanceof SandboxError ? (error.detail ?? error.message) : describe(error)) });
    } finally {
      measuring = false;
    }
  };
  void measure();
  session.usageTimer = setInterval(() => void measure(), USAGE_INTERVAL_MS);
  session.usageTimer.unref();
}

/**
 * 로그 구독(followLogs)은 세션이 준비된 뒤에야 붙으므로, 시작에 실패하면 죽은 컨테이너의 줄이 실행 탭에 하나도 남지 않는다(#718).
 * 실패한 그 순간 서비스마다 마지막 줄을 한 번 읽어(따라가지 않는다) 로그에 더한다. 못 읽어도 실패 알림은 그대로 간다
 */
async function captureFailureLogs(session: Session): Promise<void> {
  const isNew = skipAlreadySeen(session.record.logs().flatMap((event) => (event.type === 'log' ? [event] : [])));
  const signal = AbortSignal.any([session.stop.signal, AbortSignal.timeout(FAILURE_LOG_TIMEOUT_MS)]);
  try {
    for await (const line of session.sandbox.logs({ tail: FAILURE_LOG_TAIL, follow: false, signal })) {
      if (signal.aborted) break;
      const event = { type: 'log', service: line.service, text: line.text, at: line.at.toISOString() } as const;
      if (isNew(event)) emit(session, event);
    }
  } catch {
    // 도커에 닿지 않거나 시간이 다 됐다. 실패 이유에는 이미 앱 로그의 마지막 줄이 붙어 있다
  }
}

function followLogs(session: Session, tail: number): void {
  session.logFollower?.abort();
  const follower = new AbortController();
  session.logFollower = follower;
  const signal = AbortSignal.any([follower.signal, session.stop.signal]);
  // 다시 붙을 때 --tail이 재시작하지 않은 컨테이너(DB, edge)의 줄까지 다시 보내므로 이미 받은 줄은 건너뛴다
  const isNew = skipAlreadySeen(session.record.logs().flatMap((event) => (event.type === 'log' ? [event] : [])));

  void (async () => {
    try {
      for await (const line of session.sandbox.logs({ signal, tail })) {
        const event = { type: 'log', service: line.service, text: line.text, at: line.at.toISOString() } as const;
        if (isNew(event)) emit(session, event);
      }
    } catch {
      // 구독을 다시 붙이거나 세션을 멈추면 끊기는 것이 정상이다
    }
  })();
}

const mergePreviewBook = new MergePreviewBook();

/** 세션을 병합 미리 재생이 읽는 모양으로 바꾼다(ADR-267) */
function previewParty(session: Session): PreviewParty {
  const id = session.snapshot.id;
  return {
    id,
    projectId: session.snapshot.projectId,
    ...(session.snapshot.owner ? { owner: session.snapshot.owner } : {}),
    ...(session.snapshot.label ? { label: session.snapshot.label } : {}),
    head: () => {
      const latest = session.snapshot.checkpoints[0];
      return latest ? { sha: latest.sha, at: latest.createdAt } : undefined;
    },
    gitDir: session.checkpoints.gitDir,
    // 멈추거나 지워졌거나 켜지 못한 세션은 비교하지 않고, 도는 사이 그렇게 되면 늦은 결과를 버린다
    alive: () => store.sessions.get(id) === session && !session.stop.signal.aborted && session.snapshot.status !== 'stopped' && session.snapshot.status !== 'failed',
    entries: () => session.snapshot.mergePreview ?? [],
    setEntries: (entries) => {
      const before = session.snapshot.mergePreview ?? [];
      const same = (a: MergePreviewEntry, b: MergePreviewEntry): boolean => a.peer === b.peer && a.mine === b.mine && a.theirs === b.theirs && a.state === b.state && a.total === b.total && a.reason === b.reason && a.peerLabel === b.peerLabel;
      if (before.length === entries.length && before.every((entry, index) => same(entry, entries[index]!))) return;
      session.snapshot.mergePreview = entries.length > 0 ? entries : undefined;
      schedulePersist(session);
      notifyAgentsChanged();
    },
    notice: (text) => emit(session, { type: 'notice', text, at: new Date().toISOString() }),
  };
}

function previewParties(): PreviewParty[] {
  return [...store.sessions.values()].map(previewParty);
}

/** 멈추거나 지울 때 다른 세션의 병합 미리 재생 항목에서 이 세션을 뺀다. 알림 기능이라 실패해도 멈추기·지우기를 막지 않는다(로그만 남긴다) */
function forgetMergePreviewPeer(id: string): void {
  try {
    forgetPeer(previewParties(), id);
  } catch (error) {
    console.error('[b-studio] 병합 미리 재생 항목을 정리하지 못했습니다', describe(error));
  }
}

/**
 * 새 체크포인트가 생긴 직후 같은 프로젝트의 다른 세션과 병합을 미리 재생해 충돌이면 알린다(ADR-267). 기다리지 않는다: 체크포인트·게이트·세션 응답은
 * 이 결과와 상관없다. 도는 사이 새 체크포인트가 생기면 끝난 뒤 한 번 더 돈다. 어떤 실패도 세션에 번지지 않는다(콘솔에만 남긴다)
 */
function scheduleMergePreview(session: Session): void {
  if (session.mergePreviewBusy) {
    session.mergePreviewAgain = true;
    return;
  }
  session.mergePreviewBusy = true;
  void (async () => {
    try {
      do {
        session.mergePreviewAgain = false;
        await previewAfterCheckpoint({ me: previewParty(session), all: previewParties(), book: mergePreviewBook });
      } while (session.mergePreviewAgain && !session.stop.signal.aborted);
    } catch (error) {
      console.error('[b-studio] 병합 미리 재생에 실패했습니다', describe(error));
    } finally {
      session.mergePreviewBusy = false;
    }
  })();
}

/**
 * 새 체크포인트가 앞 체크포인트 대비 얼마나 바꿨는지 세고, 알릴 만큼 크면 세션 알림을 한 번 낸다(ADR-269). 기다리지 않는다: 체크포인트·게이트·세션 응답은 이 결과와 상관없다.
 * 셀 수 없으면(앞 체크포인트 없음·git 실패·읽을 수 없는 출력) 0으로 세지 않고 알리지도 않는다. 어떤 실패도 세션에 번지지 않는다(콘솔에만 남긴다)
 */
function scheduleChangeSize(session: Session, sha: string): void {
  void (async () => {
    try {
      const numstat = await session.checkpoints.changeNumstat(sha);
      const view = numstat === undefined ? undefined : changeSizeView(measureChangeSize(numstat), sha);
      // 센 동안 세션이 멈췄거나 더 새 체크포인트가 남았으면 이 결과는 낡았다
      if (store.sessions.get(session.snapshot.id) !== session || session.stop.signal.aborted || session.snapshot.checkpoints[0]?.sha !== sha) return;
      const before = session.changeSize;
      session.changeSize = view;
      if (view && before?.sha !== sha) emit(session, { type: 'notice', text: changeSizeNotice(view), at: new Date().toISOString() });
      if (view || before) notifyAgentsChanged();
    } catch (error) {
      console.error('[b-studio] 체크포인트의 변경 크기를 세지 못했습니다', describe(error));
    }
  })();
}

/** 가장 최근 체크포인트가 알릴 만큼 컸다는 표시(ADR-269). 그 체크포인트가 지금 최신일 때만 있다(되돌리기·새 체크포인트가 지나가면 없다) */
export function sessionChangeSize(id: string): ChangeSizeView | undefined {
  const session = store.sessions.get(id);
  const size = session?.changeSize;
  return size && session?.snapshot.checkpoints[0]?.sha === size.sha ? size : undefined;
}

/**
 * desk 사이드바에 보일 세션의 Git 브랜치(#1675). b-studio가 기억해 둔 값이다(분리된 HEAD처럼 기억하지 못한 모양이면 없다). git을 부르지 않는다
 */
export function sessionBranch(id: string): string | undefined {
  return store.sessions.get(id)?.git?.branch;
}

/**
 * 마지막 체크포인트 이후 바뀐 파일 수(#1675). 변경 화면(`liveChanges`)과 같은 기준으로(보호 경로 제외) 세지만, 세션 목록을 만들 때마다 git을 부르지 않도록
 * 세션마다 5초 동안 기억하고 동시에 2개까지만 읽는다. 처음·읽지 못했을 때는 undefined(모름)다. 값이 바뀌면 목록을 다시 만들게 알린다.
 * 멈춘 세션은 읽지 않는다
 */
const pendingFilesCache = createPendingCountCache({
  read: async (id) => {
    const session = store.sessions.get(id);
    if (!session || session.stop.signal.aborted) return undefined;
    const pending = await session.checkpoints.pendingChanges();
    return pending.filter((change) => !isDeniedPath(change.file)).length;
  },
  onChange: notifyAgentsChanged,
});

export function sessionPendingFiles(id: string): number | undefined {
  return store.sessions.get(id) ? pendingFilesCache.get(id) : undefined;
}

function emit(session: Session, event: StudioEvent): void {
  // 기록에 쌓는 일은 SessionRecord가 한다(Rust, ADR-203): 자주 오는 사용량·파일 변경 알림은 쌓지 않고, log는 logs에, 나머지는 history에 쌓는다.
  // 돌려주는 값은 "updatedAt을 바꾸고 저장을 예약할 것인가"(쌓았고 log가 아닐 때)다
  let schedule: boolean;
  try {
    schedule = session.record.push(event);
  } catch (error) {
    // JSON으로 쓸 수 없는 이벤트(옛 구현은 배열에 그대로 넣었다). 기록에 남지 못했다는 사실을 알리고, 구독자에게는 그대로 전달한다
    console.error('[b-studio] 세션 기록에 이벤트를 쌓지 못했습니다', event.type, describe(error));
    schedule = event.type !== 'log';
  }
  if (schedule) {
    session.updatedAt = new Date().toISOString();
    schedulePersist(session);
  }
  for (const listener of session.listeners) listener(event);
  // desk의 목록 통로(#923)가 다시 계산하게 알린다. 로그 줄은 너무 잦고 목록에 보이지 않으므로 뺀다
  if (event.type !== 'log') notifyAgentsChanged();
}

/** 저장할 상태에서 history를 뺀 것. 키 순서가 파일의 키 순서다(`version`·`savedAt`·`owner`·`snapshot` 뒤에 history가 오고 나머지가 이 순서로 온다) */
function persistedBody(session: Session): PersistedBody {
  return {
    version: 1,
    savedAt: session.updatedAt,
    owner: { pid: process.pid },
    snapshot: session.snapshot,
    demoIndex: session.demoIndex,
    sourceDirtyFiles: session.sourceDirtyFiles,
    ...(session.agentLedger ? { agentLedger: serializeAgentLedger(session.agentLedger) } : {}),
    ...(session.terminalConversation ? { terminalConversation: session.terminalConversation } : {}),
    ...(session.terminalAutoTier ? { terminalAutoTier: session.terminalAutoTier } : {}),
    sandbox: { id: session.sandbox.id, provider: session.provider },
    previewToken: session.previewToken,
    git: session.git,
    // 키를 더하지 않으면 저장 파일의 바이트가 그대로다(옛 파일과 같다)
    ...(session.keptAgentChanges && session.keptAgentChanges.length > 0 ? { keptAgentChanges: session.keptAgentChanges } : {}),
    ...(session.gatedCheckpoints && session.gatedCheckpoints.length > 0 ? { gatedCheckpoints: session.gatedCheckpoints } : {}),
    ...(session.restoreNotice ? { restoreNotice: session.restoreNotice } : {}),
  };
}

/** `Persister`가 쓰기를 시작할 때 부르는 상태: 파일 경로와 `head`·`tail`. 이 두 글자 사이에 Rust가 기록의 저장용 history를 끼운다 */
function persistState(session: Session): { file: string; head: string; tail: string } {
  return { file: sessionFile(stateDirOf(session.snapshot)), ...splitPersisted(persistedBody(session)) };
}

/** 도구 호출마다 이벤트가 오므로 모아서 쓴다(Rust가 500ms 모은다). 이미 예약돼 있으면 아무것도 하지 않는다 */
function schedulePersist(session: Session): void {
  session.persist.schedule();
}

/** 쓰기를 차례로 이어 붙여 같은 임시 파일을 동시에 쓰지 않는다. 저장에 실패해도 세션은 계속한다 */
function flushPersist(session: Session): Promise<void> {
  return session.persist.flush();
}

interface PreviewConfig {
  domain: string;
  port: number;
  bind: string;
}

/**
 * JANGSEUNG_PREVIEW_DOMAIN을 정하면 원격 미리보기 게이트웨이를 켠다.
 * 기본 바인드 주소는 루프백이라, 다른 PC에 공개하려면 운영자가 JANGSEUNG_PREVIEW_BIND를 명시해야 한다
 */
function previewConfig(): PreviewConfig | undefined {
  const domain = readEnv(process.env, 'JANGSEUNG_PREVIEW_DOMAIN')?.trim().toLowerCase();
  if (!domain) return undefined;
  const port = Number(readEnv(process.env, 'JANGSEUNG_PREVIEW_PORT') ?? 4100);
  if (!/^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/.test(domain) || !Number.isInteger(port) || port < 1 || port > 65535) {
    throw new StudioError(500, `JANGSEUNG_PREVIEW_DOMAIN은 점이 들어간 호스트 이름, JANGSEUNG_PREVIEW_PORT는 포트 번호여야 합니다 (지금 값: ${domain}, ${readEnv(process.env, 'JANGSEUNG_PREVIEW_PORT') ?? 4100})`);
  }
  return { domain, port, bind: readEnv(process.env, 'JANGSEUNG_PREVIEW_BIND')?.trim() || '127.0.0.1' };
}

/** HMR로 모듈이 다시 불러와져도 같은 포트를 두 번 열지 않도록 전역에 둔다 */
function ensurePreviewGateway(config: PreviewConfig): void {
  if (store.previewGateway) return;
  const server = createPreviewGateway({ domain: config.domain, resolve: resolvePreview, access: previewAccess() });
  server.on('error', (error) => console.error('[b-studio] 미리보기 게이트웨이를 열지 못했습니다', error));
  server.listen(config.port, config.bind);
  store.previewGateway = server;
}

/** 준비된 세션의 managed 서비스로만 넘긴다. 토큰은 시간 차로 추측하지 못하게 비교한다 */
async function resolvePreview(target: PreviewTarget): Promise<string | undefined> {
  const session = store.sessions.get(target.sessionId);
  if (!session || session.snapshot.status !== 'ready') return undefined;
  const expected = Buffer.from(session.previewToken);
  const given = Buffer.from(target.token);
  if (expected.length !== given.length || !timingSafeEqual(expected, given)) return undefined;
  if (!session.project.managed.some(([name]) => name === target.service)) return undefined;
  return (await session.sandbox.endpoint(target.service)).url;
}

function previewUrlFor(session: Session, service: string): string | undefined {
  const config = previewConfig();
  if (!config) return undefined;
  return `http://${previewHost({ service, sessionId: session.snapshot.id, token: session.previewToken }, config.domain)}:${config.port}`;
}

/** 티켓은 iframe이 곧바로 여는 데만 쓰므로 짧게 둔다 */
const PREVIEW_TICKET_MS = 60_000;

/**
 * 스튜디오 인증을 켰을 때 게이트웨이의 접근 확인. 인증을 끈 개인 PC에서는 호스트 이름의 토큰만으로 연다.
 * 티켓은 한 번만 쓰도록 사용한 값을 만료 때까지 기억하고, 확인 중 오류가 나면 열지 않는 쪽으로 실패한다
 */
function previewAccess(): PreviewAccess | undefined {
  if (authConfig().mode === 'none') return undefined;
  const used = (store.previewTickets ??= new Map());
  return {
    cookieName: PREVIEW_COOKIE,
    redeem(host, ticket) {
      const now = Date.now();
      for (const [nonce, expiresAt] of used) if (expiresAt <= now) used.delete(nonce);
      try {
        const config = authConfig();
        const grant = verifyPreviewGrant(ticket, 'ticket', host, config, now, readRevocations());
        if (!grant?.nonce || used.has(grant.nonce)) return undefined;
        used.set(grant.nonce, grant.expiresAt);
        // 미리보기 쿠키가 스튜디오 로그인보다 오래가지 않게 한다
        const expiresAt = Math.min(now + config.sessionHours * 3_600_000, grant.sessionExpiresAt ?? Number.POSITIVE_INFINITY);
        const cookie = signPreviewGrant('cookie', { host: grant.host, user: grant.user, sid: grant.sid, issuedAt: now, expiresAt }, config);
        return { cookie, maxAgeSeconds: Math.max(1, Math.floor((expiresAt - now) / 1_000)) };
      } catch (error) {
        console.error('[b-studio] 미리보기 티켓을 확인하지 못했습니다', error);
        return undefined;
      }
    },
    allows(host, cookie) {
      try {
        return verifyPreviewGrant(cookie, 'cookie', host, authConfig(), Date.now(), readRevocations()) !== undefined;
      } catch (error) {
        console.error('[b-studio] 미리보기 쿠키를 확인하지 못했습니다', error);
        return false;
      }
    },
  };
}

/** 미리보기 iframe이 열 주소. 인증을 켰으면 게이트웨이가 그 호스트 전용 쿠키로 바꿔 줄 1회용 티켓을 붙인다 */
export function previewAccessUrl(id: string, service: string, requestedPath: string, viewer: { user: string; sid?: string; sessionExpiresAt?: number }): string {
  const session = requireSession(id);
  const base = session.snapshot.services.find((candidate) => candidate.name === service)?.previewUrl;
  if (!base) throw new StudioError(409, `${service} 서비스의 미리보기 주소가 없습니다. 원격 미리보기를 켜고 서비스가 준비된 뒤 다시 여세요`);
  const target = safePreviewPath(requestedPath);
  const config = authConfig();
  if (config.mode === 'none') return new URL(target, base).toString();
  const url = new URL(ACCESS_PATH, base);
  const now = Date.now();
  const ticket = signPreviewGrant(
    'ticket',
    { host: url.hostname, user: viewer.user, sid: viewer.sid, issuedAt: now, expiresAt: now + PREVIEW_TICKET_MS, nonce: randomBytes(16).toString('hex'), sessionExpiresAt: viewer.sessionExpiresAt },
    config,
  );
  url.searchParams.set('ticket', ticket);
  url.searchParams.set('next', target);
  return url.toString();
}

/**
 * 세션 터미널(#673)을 쓸 수 있는가. 판정은 terminal-allowed.ts에 있다(health와 같은 판정): 개인 PC 모드에서만 열고,
 * 이 컴퓨터 방식은 지원 경로라 실험 기능 없이, 컨테이너 방식은 실험 기능을 켰을 때만 연다(ADR-200).
 * 다른 실험 기능은 숨기기만 하지만(ADR-166) 이것은 막는다 — 새로 여는 입력 통로이고, 여러 사람이 쓰는 서버에서는 누구의 터미널에 누가 붙는지를 아직 정하지 않았다
 */
export { sessionTerminalAllowed };

/**
 * 세션 터미널이 붙을 자리: 샌드박스 id(컨테이너 이름과 라벨), 작업 복사본, 프로젝트 id(홈 볼륨).
 * 서비스가 떠 있을 필요는 없다. 터미널의 컨테이너는 작업 복사본만 붙이므로, 샌드박스를 아직 켜지 않은 세션(개인 PC 모드의 지연 기동)에서도,
 * 켜다 실패한 세션(#943, 다음 필요에 다시 켠다)에서도 연다. 멈춘 세션은 정리된 샌드박스의 것이라 열지 않는다
 */
export function sessionTerminalTarget(id: string): {
  sandboxId: string;
  root: string;
  projectId: string;
  homeUser?: string;
  evaluationAssets?: readonly string[];
  alive: () => boolean;
  onViolation: (reason: string) => void;
  gateway: () => Promise<AgentGatewayAddress>;
  cli: HostCliKind;
  /** 세션의 백엔드. 컨테이너 방식이 띄울 수 있는지(허용 목록) 띄우기 전에 본다(ADR-245) */
  backend: string;
  resumeConversation: () => string | undefined;
  accountDir: () => Promise<string | undefined>;
  model?: string;
  /** 모델 "자동" 세션이면 있다(#1842): 띄울 때 첫 요청·캐시된 한도·앞서 고른 단계로 실제 단계를 고른다 */
  resolveModel?: (initialPrompt: string | undefined) => Promise<{ model?: string; opened?: () => void }>;
  draftFile?: string;
  /** 화면 꼬리를 가려 저장·재생할 설정(ADR-303) */
  scrollback: { file: string; redact: (text: string) => string };
  selfAgent?: () => Promise<{ profile: Record<string, unknown>; apiKey?: string }>;
  /** 컨테이너 방식 API 모드: 모델 키 없이 서버 프록시 주소와 세션 토큰을 건넨다(ADR-247) */
  selfAgentProxy?: () => Promise<AgentSelfProxy>;
} {
  if (!sessionTerminalAllowed()) throw new StudioError(403, terminalClosedMessage());
  const session = requireSession(id);
  // Command Code 세션은 이 컴퓨터 방식 + 실험 스위치에서만 띄운다. 아니면 claude를 대신 띄우지 않고 까닭을 알린다(ADR-233)
  if (sessionBackend(session.snapshot) === 'commandcode') {
    const refused = commandCodeTerminalReason(sessionTerminalMode());
    if (refused) throw new StudioError(409, refused);
  }
  // OpenCode 세션도 같다(ADR-241)
  if (sessionBackend(session.snapshot) === 'opencode') {
    const refused = openCodeTerminalReason(sessionTerminalMode());
    if (refused) throw new StudioError(409, refused);
  }
  // Gemini 세션도 같다(ADR-242)
  if (sessionBackend(session.snapshot) === 'gemini') {
    const refused = geminiTerminalReason(sessionTerminalMode());
    if (refused) throw new StudioError(409, refused);
  }
  // 서버가 작업 폴더에 쓰고 판정하는 동안에는 열지 않는다. 열면 CLI·사람이 같은 폴더에 쓰고, CLI의 훅이 서버가 연 실행에 붙는다(ADR-224)
  if (session.serverApplying === true) throw new StudioError(409, '서버가 이 세션에 변경을 쓰고 검증하는 중이라 터미널을 열 수 없습니다. 끝난 뒤 다시 여세요');
  // 열려는 시도부터 센다(열다 실패해도 감시·관문이 붙었을 수 있다). 서버가 쓰는 길(applyServerChanges)이 이 표를 본다
  session.terminalOpened = true;
  // 멈추기 시작한 순간부터 받지 않는다. 상태는 정리가 다 끝나야 stopped로 바뀌므로(몇 초), 상태만 보면 그 사이에 열린 터미널의
  // 컨테이너가 정리 뒤에 남는다. 중지 신호는 stopSession이 맨 먼저 올린다
  const alive = (): boolean => terminalSessionAlive(session);
  const homeUser = terminalHomeUser(authConfig().mode, session.snapshot.owner);
  if (!alive()) throw new StudioError(409, '멈춘 세션에서는 터미널을 열 수 없습니다. 이어서 작업(Ctrl-b r)한 뒤 다시 여세요');
  return {
    sandboxId: session.sandbox.id,
    root: session.project.root,
    projectId: session.snapshot.projectId,
    // 인증을 켠 서버 방식이면 컨테이너 홈 볼륨(로그인·설치한 CLI)을 세션 주인별로 가른다. 개인 PC 방식은 옛 이름 그대로
    ...(homeUser !== undefined ? { homeUser } : {}),
    evaluationAssets: session.project.spec.workflow?.evaluationAssets,
    alive,
    // 감시가 찾은 위반(관문 파일 변조, 훅 없이 뜬 CLI)을 세션 쪽에서 처리한다
    onViolation: (reason: string) => terminalViolation(id, reason),
    // 관문은 세션에 하나다. 터미널을 다시 열어도 같은 것을 쓴다
    gateway: () => ensureSessionGateway(id, () => terminalGatewayHandlers(id)),
    cli: terminalCliKind(session),
    backend: sessionBackend(session.snapshot),
    // 기억한 대화가 지금 띄울 CLI의 것일 때만 이어 붙인다(#872). 열 때마다 새로 묻는다
    resumeConversation: () => {
      // 멈춘 세션이어도 던지지 않는다(여는 쪽이 세션 상태를 따로 본다)
      const live = store.sessions.get(id);
      const remembered = live?.terminalConversation;
      if (!live) return undefined;
      // 자체 CLI는 이어 붙이기(--resume)를 받지 않는다
      if (selfAgentTerminal(live)) return undefined;
      return remembered && remembered.cli === terminalCliKind(live) ? remembered.id : undefined;
    },
    // 세션의 AI 계정의 설정 폴더(#885). 열 때마다 목록에서 다시 찾는다. 계정이 목록에서 빠졌으면 다른 계정으로 띄우지 않고 던진다
    accountDir: async () => (await sessionAccount(session.snapshot)).configDir,
    ...terminalModel(session),
    ...(selfAgentTerminal(session) ? (sessionTerminalMode() === 'host' ? { selfAgent: () => selfAgentModel(session) } : { selfAgentProxy: () => selfAgentProxyModel(id, session) }) : {}),
    // 입력창에 쓰다 만 글을 저장·복원한다(ADR-237). 입력창 모양을 확인한 claude만. 자체 CLI·codex는 모양을 확인하지 못해 읽지 않는다
    ...(terminalCliKind(session) === 'claude' && !selfAgentTerminal(session) ? { draftFile: terminalDraftFile(session) } : {}),
    // 화면 꼬리를 가려 세션 상태 폴더에 남긴다(ADR-303). 가림은 활동 기록과 같은 수단(세션 샌드박스가 아는 비밀 값 + 모양으로 아는 자격 증명)
    scrollback: { file: terminalScrollbackFile(stateDirOf(session.snapshot)), redact: activityRedactor(session) },
  };
}

/**
 * API 모드 세션의 이 컴퓨터 방식 터미널은 claude가 아니라 b-studio의 자체 CLI를 띄운다(ADR-226). 컨테이너 방식(실험)은 컨테이너에 자체 CLI가 없어 옛 동작 그대로다
 */
function selfAgentTerminal(session: Session): boolean {
  // 컨테이너 방식은 모델 프록시가 설정됐을 때만 api를 받는다(설정이 없으면 containerPreflight가 띄우기 전에 거절하므로 옛 판정 그대로 자체 CLI가 아니다, ADR-247)
  return sessionBackend(session.snapshot) === 'api' && (sessionTerminalMode() === 'host' || modelProxyReady());
}

/**
 * 자체 CLI의 모델 파일에 쓸 모델과 키. 세션이 고른 모델(없으면 라우팅)을 쓰고, 키는 서버 환경에서만 읽는다.
 * 키가 없으면 CLI가 시작하자마자 끝나므로 터미널을 열지 않고 사유를 화면에 올린다(빈 키로 대신하지 않는다)
 */
async function selfAgentModel(session: Session): Promise<{ profile: Record<string, unknown>; apiKey?: string }> {
  let profile: ModelProfile;
  try {
    profile = routingDecision('API 모드 터미널', 'build', session.snapshot.modelId).selected;
  } catch (error) {
    throw new StudioError(409, `API 모드 터미널에서 쓸 모델을 정하지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
  }
  const name = apiKeyEnvName(profile);
  const apiKey = process.env[name]?.trim();
  // 이 컴퓨터의 OpenAI 호환·Google 서버(Ollama 등)는 키 없이 된다. 클라이언트·자체 CLI와 같은 규칙이다(keylessLocal)
  if (!apiKey && keylessLocal(profile)) return { profile: { ...profile } };
  if (!apiKey) throw new StudioError(409, `API 모드 터미널에서 쓸 모델(${profile.id})의 키가 서버 환경에 없습니다. 환경 변수 ${name}을(를) 설정한 뒤 서버를 다시 띄우세요`);
  return { profile: { ...profile }, apiKey };
}

/**
 * 컨테이너 방식 자체 CLI가 쓸 모델 설정과 서버 프록시 주소·세션 토큰(ADR-247). **모델 키는 읽지도 돌려주지도 않는다** — 컨테이너에는 키가 없고 서버가 프록시에서 키를 붙인다.
 * 세션이 고른 모델(없으면 라우팅)이 anthropic이고 운영자가 허용한 모델 목록에 있을 때만 쓴다. 아니면 다른 모델로 바꿔 쓰지 않고 까닭을 알리며 열지 않는다.
 * 토큰은 세션마다 하나이고(남은 것이 통하면 그대로), 세션이 멈추거나 터미널이 닫히면 무효다
 */
async function selfAgentProxyModel(id: string, session: Session): Promise<AgentSelfProxy> {
  const { profile } = selfAgentProxyChoice(session);
  // 컨테이너에는 전용 귀의 주소만 준다(본 서버 주소·포트를 주지 않는다). 귀를 먼저 띄우고 토큰을 낸다
  const url = modelProxyContainerUrl(await ensureModelProxyListener());
  const token = issueModelProxyToken({
    sessionId: id,
    ...(session.snapshot.owner !== undefined ? { owner: session.snapshot.owner } : {}),
    // 세션 객체는 이어서 작업할 때 바뀐다: 부를 때마다 id로 다시 찾는다. 세션이 없거나 멈췄으면 토큰은 거절된다
    alive: () => {
      const live = store.sessions.get(id);
      return live !== undefined && terminalSessionAlive(live);
    },
  });
  return { profile: { ...profile }, url, token };
}

/** 컨테이너 방식 자체 CLI가 쓸 모델을 정한다(토큰은 내지 않는다). 프록시 설정이 없거나 모델이 맞지 않으면 던진다 — AI 리뷰의 고침을 보내기 전 확인에도 쓴다 */
function selfAgentProxyChoice(session: Session): { config: ModelProxyConfig; profile: ModelProfile } {
  const resolution = modelProxyResolution();
  if (!resolution.ready) throw new StudioError(409, `API 모드 터미널의 모델 프록시를 쓸 수 없습니다: ${resolution.reason}`);
  let profile: ModelProfile;
  try {
    profile = routingDecision('API 모드 터미널', 'build', session.snapshot.modelId).selected;
  } catch (error) {
    throw new StudioError(409, `API 모드 터미널에서 쓸 모델을 정하지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
  }
  if (profile.provider !== 'anthropic') throw new StudioError(409, `서버 모델 프록시는 anthropic 모델만 받습니다(${profile.id}는 ${profile.provider})`);
  if (!resolution.config.models.includes(profile.model)) throw new StudioError(409, `운영자가 서버 모델 프록시에 허용하지 않은 모델입니다: ${profile.model}`);
  return { config: resolution.config, profile };
}

/**
 * 터미널 CLI에 넘길 모델(#988). 라우팅이나 사람이 고른 모델이 세션에 있으면 CLI를 처음 띄울 때 넘긴다.
 * CLI 백엔드(claude-code·codex) 세션만 넘긴다. API 세션의 모델 id는 API 레지스트리 이름이라 CLI가 모른다
 */
function terminalModel(session: Session): { model?: string; resolveModel?: (initialPrompt: string | undefined) => Promise<{ model?: string; opened?: () => void }> } {
  const backend = sessionBackend(session.snapshot);
  if (backend !== 'claude-code' && backend !== 'codex') return {};
  const model = cliModelOverride(session.snapshot.modelId);
  // "자동"은 CLI가 모르는 이름이다(`claude --model auto`는 unrecognized_model로 끝난다, 트러블슈팅 880). 그대로 넘기지 않고 띄울 때 고른다(#1842)
  if (isAutoModel(model)) {
    // 자동 고르기는 Claude의 단계다. 다른 CLI는 모델 없이(로그인 계정의 기본 모델로) 띄운다
    if (backend !== 'claude-code') return {};
    return { resolveModel: (initialPrompt) => chooseAutoTerminalModel(session, initialPrompt) };
  }
  return model ? { model } : {};
}

/**
 * "자동" 세션의 터미널을 띄울 때 넘길 단계(#1842). 한도는 세션 계정의 캐시된 값만 본다(사용량 카드가 읽어 둔 값, 사용량 API를 새로 부르지 않는다).
 * 계정을 찾지 못하거나 캐시가 없으면 모름이다. 고르지 못하면 모델 없이(로그인 계정의 기본 모델로) 띄우고 까닭을 알린다 — "자동"을 넘기지는 않는다
 */
async function chooseAutoTerminalModel(session: Session, initialPrompt: string | undefined): Promise<{ model?: string; opened?: () => void }> {
  let quota;
  try {
    const { configDir } = await sessionAccount(session.snapshot);
    const account = { id: session.snapshot.accountId ?? 'claude-code', backend: 'claude-code', ...(configDir ? { configDir } : {}) };
    // 소모 속도 표본도 함께 넘긴다(#1864). 바닥 예상이 초기화보다 이르면 한 단계 내린다
    quota = routingQuota(usageLimits().cached(account), usageLimits().fiveHourSamples(account));
  } catch {
    quota = undefined;
  }
  let choice;
  try {
    choice = chooseTerminalAutoModel({ ...(initialPrompt !== undefined ? { initialPrompt } : {}), ...(session.terminalAutoTier ? { stickyTier: session.terminalAutoTier } : {}), ...(quota ? { quota } : {}), nowMs: Date.now() });
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    return {
      opened: () => {
        session.terminalAutoLaunch = undefined;
        emit(session, { type: 'notice', text: `모델 자동 고르기에 실패해 로그인 계정의 기본 모델로 터미널을 띄웁니다: ${reason}`, at: new Date().toISOString() });
      },
    };
  }
  return {
    model: choice.tier,
    opened: () => {
      session.terminalAutoTier = choice.tier;
      session.terminalAutoLaunch = choice.tier;
      emit(session, { type: 'notice', text: choice.notice, at: new Date().toISOString() });
      schedulePersist(session);
    },
  };
}

/**
 * 복사 모드 세션 폴더를 claude의 폴더 신뢰에 적는다(ADR-222). 이 컴퓨터 방식 터미널의 claude가 쓰는 세션만 적는다 — 컨테이너 방식의 claude는
 * 컨테이너 안의 설정을 읽어 이 기록이 닿지 않는다. 사용자가 연 로컬 폴더는 부르지 않는다. 던지지 않는다: 실패하면 사유를 세션에 남기고 알림을 낸다
 */
async function recordFolderTrust(session: Session, seeded: boolean, folders: readonly (readonly [work: string, source: string])[]): Promise<void> {
  try {
    if (!sessionTerminalAllowed() || sessionTerminalMode() !== 'host' || terminalCliKind(session) !== 'claude' || selfAgentTerminal(session)) return;
    // 다른 세션에서 이어받은 세션(작업 분해 레인·통합)의 내용에는 에이전트가 쓴 것이 섞여 있다. 훅이 부르는 스크립트처럼 설정 파일만 견줘서는
    // 알 수 없는 것이 있어, 사람이 믿은 원본의 내용이 아니므로 적지 않는다(신뢰 창이 뜬다)
    if (seeded) {
      session.folderTrust = { recorded: false, reason: '다른 세션에서 이어받은 세션이라(에이전트가 쓴 내용이 섞여 있다) 폴더 신뢰를 적지 않았습니다' };
      return;
    }
    const { configDir } = await sessionAccount(session.snapshot);
    const pairs = [...new Map(folders.map(([work, original]) => [work, original] as const))];
    // 세션 폴더의 내용은 원본에서 왔다. 짝마다 그 원본(모노레포면 저장소 루트와 하위 폴더 각각)을 사람이 믿었어야 한다. 하나라도 아니면 아무것도 적지 않는다
    // (믿은 기록이 없거나 파일이 없는 것은 흔한 경우라 알림 없이 터미널 레인 안내로 두고, 파일을 읽지 못했으면 알린다)
    for (const [, original] of pairs) {
      const source = await sourceFolderTrusted(original, { sessionsRoot: sessionsRoot(), ...(configDir ? { configDir } : {}) });
      if (source.trusted) continue;
      session.folderTrust = { recorded: false, reason: source.reason, ...(source.notTrusted || source.missing ? { source: original } : {}) };
      if (!source.missing && !source.notTrusted) {
        emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (${source.reason})`, at: new Date().toISOString() });
      }
      return;
    }
    // 에이전트가 이어받은 세션(작업 분해 레인)에서 훅·MCP 설정을 바꿨으면 그 내용은 사람이 믿은 원본이 아니다. 하나라도 다르면 아무것도 적지 않는다
    for (const [folder, original] of pairs) {
      const changed = await execSurfaceChange(folder, original);
      if (changed) {
        const reason = `세션 폴더의 ${changed}이(가) 원본과 달라 신뢰를 적지 않았습니다`;
        session.folderTrust = { recorded: false, reason };
        emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 않았습니다. 터미널에서 claude가 폴더 신뢰를 물으면 확인하고 고르세요 (${reason})`, at: new Date().toISOString() });
        return;
      }
    }
    let failure: { reason: string; missing?: true } | undefined;
    for (const [folder] of pairs) {
      const result = await trustSessionFolder(folder, { sessionsRoot: sessionsRoot(), ...(configDir ? { configDir } : {}) });
      if (!result.ok) failure ??= { reason: result.reason, ...(result.missing ? { missing: true as const } : {}) };
    }
    if (failure === undefined) {
      session.folderTrust = { recorded: true };
      return;
    }
    session.folderTrust = { recorded: false, reason: failure.reason };
    // 설정 파일이 아예 없으면(claude를 한 번도 쓰지 않은 계정) 세션 알림은 내지 않는다. 터미널 레인이 신뢰 창 안내를 사유와 함께 보인다
    if (!failure.missing) {
      emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (${failure.reason})`, at: new Date().toISOString() });
    }
  } catch (error) {
    session.folderTrust = { recorded: false, reason: describe(error) };
    emit(session, { type: 'notice', text: `claude의 폴더 신뢰를 적지 못했습니다. 터미널에서 claude가 폴더 신뢰를 물으면 직접 고르세요 (${describe(error)})`, at: new Date().toISOString() });
  }
}

/** 폴더 신뢰를 적지 못한 세션의 사유. 적었거나 적으려 하지 않았으면 undefined(터미널 레인이 신뢰 창 안내를 이때만 보인다) */
export function sessionFolderTrustFailure(id: string): string | undefined {
  const trust = store.sessions.get(id)?.folderTrust;
  return trust && !trust.recorded ? trust.reason : undefined;
}

/** 사람이 claude에서 한 번 믿으면 다음 세션부터 신뢰를 묻지 않는 원본 폴더. 이어받은 세션처럼 믿어도 다시 묻는 경우는 undefined */
export function sessionUntrustedSource(id: string): string | undefined {
  const trust = store.sessions.get(id)?.folderTrust;
  return trust && !trust.recorded ? trust.source : undefined;
}

/**
 * 세션 폴더의 신뢰 기록을 지운다(최선 노력, 던지지 않는다). 믿음을 줄이는 쪽이라 터미널 방식·실험 설정이 바뀐 뒤에도 지운다.
 * 설정 파일이 없으면 지울 것이 없다. 계정이 목록에서 빠졌으면 그 설정 파일을 알 수 없어 지우지 못한다(기록만 남는다)
 */
async function forgetFolderTrust(snapshot: Pick<SessionSnapshot, 'accountId' | 'mode' | 'backend' | 'workspace'>, home: string): Promise<void> {
  if (snapshot.workspace === 'local') return;
  try {
    const { configDir } = await sessionAccount(snapshot);
    const result = await untrustSessionFolders(home, { sessionsRoot: sessionsRoot(), ...(configDir ? { configDir } : {}) });
    if (!result.ok && !result.missing) console.error(`[b-studio] 폴더 신뢰 기록을 지우지 못했습니다: ${result.reason}`);
  } catch (error) {
    console.error(`[b-studio] 폴더 신뢰 기록을 지우지 못했습니다: ${describe(error)}`);
  }
}

/** 세션이 쓰는 AI 계정의 설정 폴더와 CLI 환경(#885). 기본 계정이면 둘 다 없다 */
interface SessionAccount {
  configDir?: string;
  env?: NodeJS.ProcessEnv;
}

async function sessionAccount(snapshot: Pick<SessionSnapshot, 'accountId' | 'mode' | 'backend'>): Promise<SessionAccount> {
  if (!snapshot.accountId) return {};
  const account = await findAiAccount(snapshot.accountId);
  if (!account) throw new StudioError(409, `이 세션의 AI 계정(${snapshot.accountId})이 계정 목록에 없습니다. 지운 계정으로는 다시 띄우지 않습니다. 새 세션을 만드세요`);
  if (account.backend !== sessionBackend(snapshot)) throw new StudioError(409, `이 세션의 AI 계정(${account.name})이 다른 CLI의 계정입니다`);
  const env = accountProcessEnv(account);
  return { ...(account.configDir ? { configDir: account.configDir } : {}), ...(env ? { env } : {}) };
}

/** 세션 터미널의 CLI 대화(#872) */
interface TerminalConversation {
  cli: HostCliKind;
  id: string;
}

/** 세션 기록의 대화 id를 되살린다. 모양이 틀리면 없는 것으로 본다(손으로 고친 기록, 옛 판) */
function restoreTerminalConversation(value: unknown): TerminalConversation | undefined {
  if (typeof value !== 'object' || value === null) return undefined;
  const { cli, id } = value as { cli?: unknown; id?: unknown };
  if ((cli !== 'claude' && cli !== 'codex') || !isResumableConversation(id)) return undefined;
  return { cli, id };
}

/**
 * 훅 입력에 실린 CLI 대화 id를 기억한다(#872). 꼴이 맞는 것만 받고(옵션처럼 보이는 값, 셸 글자는 버린다),
 * 바뀌었을 때만 세션 기록에 남긴다. 판정에는 쓰지 않는다
 */
function noteTerminalConversation(id: string, conversation: string): void {
  if (!isResumableConversation(conversation)) return;
  const session = terminalSession(id);
  // 자체 CLI의 대화는 이어 붙이지 않으므로 기억하지 않는다(claude의 대화 id로 남지 않게)
  if (selfAgentTerminal(session)) return;
  const cli = terminalCliKind(session);
  if (session.terminalConversation?.id === conversation && session.terminalConversation.cli === cli) return;
  session.terminalConversation = { cli, id: conversation };
  schedulePersist(session);
}

/**
 * 세션 터미널에서 띄울 CLI(#825). 세션의 백엔드가 codex면 codex, 그 밖에는 claude다(Command Code·OpenCode는 이 컴퓨터 방식 + 실험 스위치).
 * 컨테이너 방식은 claude(홈 볼륨에 설치)와 codex(에이전트 이미지)만 띄운다
 */
function terminalCliKind(session: Session): HostCliKind {
  const backend = sessionBackend(session.snapshot);
  // 컨테이너 방식은 claude와 codex만 띄운다(이미지에 넣은 codex, ADR-245). 그 밖의 백엔드(api 등)는 컨테이너 백엔드의 띄우기 전 검사(containerPreflight)가 거절하므로 claude로 대신 뜨지 않는다
  if (sessionTerminalMode() !== 'host') return backend === 'codex' ? 'codex' : 'claude';
  if (backend === 'codex') return 'codex';
  // Command Code(실험, ADR-233): 이 컴퓨터 방식이고 실험 스위치가 켜졌을 때만 띄운다. 아니면 sessionTerminalTarget이 열기 전에 거절하므로 여기서는 claude로 두지 않을 일이 없다
  if (backend === 'commandcode' && experimentalEnabled()) return 'commandcode';
  // OpenCode(실험, ADR-241)·Gemini(실험, ADR-242)도 같다
  if (backend === 'opencode' && experimentalEnabled()) return 'opencode';
  if (backend === 'gemini' && experimentalEnabled()) return 'gemini';
  return 'claude';
}

/** 터미널 실행을 실행 기록에 남길 때의 백엔드 이름 */
function terminalRunBackend(session: Session): SessionMode {
  if (selfAgentTerminal(session)) return 'api';
  const cli = terminalCliKind(session);
  return cli === 'codex' ? 'codex' : cli === 'commandcode' ? 'commandcode' : cli === 'opencode' ? 'opencode' : cli === 'gemini' ? 'gemini' : 'claude-code';
}

// ─── 세션 터미널의 관문(#673 2단계) ───────────────────────────────────────────────────────────────
//
// 터미널에서는 러너가 아니라 사용자가 CLI를 직접 몬다. b-studio는 CLI의 훅이 알려 주는 세 순간에만 붙는다:
//   요청의 시작 → 실행 한 건을 연다(run_started). 대화 창의 요청과 같은 자리(session.run)를 쓰므로 둘이 겹치지 않는다
//   쓰기 직전   → 샌드박스를 켜고 변경 전 기준(계약, 요구사항 문서)을 잡을 때까지 기다리게 한다
//   턴의 끝     → 작업 복사본의 변경을 게이트에 넣고 돌린다. 통과하면 체크포인트, 실패하면 결과를 에이전트에게 돌려준다
//
// 통과하지 못한 채 끝난 실행(재시도 상한, 취소, CLI 종료)은 대화 창의 요청과 똑같이 닫는다: 이번 실행의 변경을 마지막
// 체크포인트로 되돌리고 보관본을 남긴다. CLI가 살아 있어도 그렇게 한다 — 되돌리지 않으면 다음 실행이 검증되지 않은 변경 위에서
// 시작하고, "기준은 실행을 시작할 때의 상태"라는 게이트의 전제가 깨진다(계약을 깨는 변경이 다음 실행에서 원래 그랬던 것이 된다,
// 트러블슈팅 139). CLI에는 다음 요청 때 되돌렸다는 사실을 알려 파일을 다시 읽게 한다.
//
// 훅은 통로일 뿐이다. 훅이 불리지 않으면 검증이 돌지 않고, 검증이 돌지 않으면 체크포인트가 생기지 않는다.

const TERMINAL_MAX_VERIFY_ATTEMPTS = 3;
const TERMINAL_FALLBACK_REQUEST = '터미널에서 이어진 작업';
/** 기록에 남기는 요청 글의 상한. 붙여넣은 긴 글이 세션 기록을 채우지 않게 한다 */
const TERMINAL_REQUEST_LIMIT = 8000;
/**
 * 실행이 닫힌 뒤 늦게 도착한 텔레메트리를 그 실행의 몫으로 보는 시간(코어의 `LATE_USAGE_MS`, #726)과, 도구 호출이 연 실행에 열린 시각 앞의 요청을
 * 붙이는 시간(`EARLY_USAGE_MS`, ADR-213)은 `session-terminal-usage.ts`가 코어에서 읽는다
 */
/** 같은 requestId를 두 번 세지 않게 기억하는 개수. 세션마다 이만큼만 최근 것을 기억한다 */
const TERMINAL_SEEN_USAGE_LIMIT = 2_000;
/** 터미널 실행의 정체로 보는 기본 시간(초). 열린 실행에 이만큼 훅도 텔레메트리도 없으면 한 번 알린다(#B5) */
const TERMINAL_STALL_DEFAULT_SECONDS = 120;
const TERMINAL_STALL_NUDGE_DEFAULT_MAX = 1;
/** 재촉 상한의 위쪽 한계. 사람 몰래 반복하지 않는 것이 이 기능의 뜻이라 크게 열어 두지 않는다 */
const TERMINAL_STALL_NUDGE_LIMIT = 5;
/** 정체가 이어질 때 CLI 입력창에 보내는 재촉 글 */
const TERMINAL_STALL_NUDGE_TEXT = '멈춘 것 같습니다. 진행 상황을 확인하고 이어서 하거나, 막혔으면 이유를 알려 주세요.';

interface TerminalVerification {
  workspace: Workspace;
  tracker: ChangeTracker;
  gate: VerificationGate;
  context: ToolContext;
  /** 게이트가 돌릴 테스트 선언. 보고서를 수거할 때 체크를 서비스에 짝짓는다(ADR-153) */
  gateTests: NonNullable<NonNullable<LoadedProject['spec']['workflow']>['tests']>;
}

interface TerminalRunState {
  /** 체크포인트 제목의 바탕이 되는 첫 요청 */
  request: string;
  /** 사람이 켜 둔 확인 선언 변경 허용을 이 실행이 가져갔다(#916, ADR-164). 게이트가 바뀐 선언으로 검증한다 */
  allowCheckChanges?: boolean;
  /**
   * 읽기만 요청이다(요청 글이 AGENT_READ_ONLY_MARK로 시작한다). 이 실행에서는 파일을 바꿀 수 있는 도구를 모두 거절한다.
   * 대화 창의 "읽기만"은 읽기 전용 도구만 주는 강제였다. 터미널에서도 문장으로 부탁하지 않고 훅으로 막는다(이슈 #689).
   * 한 번 켜지면 실행이 닫힐 때까지 꺼지지 않는다. 같은 실행에 이어 온 요청에 표시가 없다고 풀어 주면, 읽기만으로 시작한 일이
   * 뒤따르는 한마디("더 자세히")에 쓰기로 바뀐다. 바꾸려면 이 실행이 끝난 뒤 표시 없이 새로 요청한다
   */
  readOnly: boolean;
  /**
   * 읽기만이 **앞선 변경이 있는 실행에 이어 켜졌다**(켜질 때 검증 상태가 이미 세워져 있었다, ADR-212, S6). 읽기만 지문은 켜지는 순간에 잡으므로 앞서 바뀐 파일이 지문에 들어가
   * 턴 끝에서 "바뀐 것 없음"으로 보인다. 이 실행은 읽기만 지름길을 타지 않고 일반 칸으로 가서 그 변경이 게이트를 지난다. 한번 켜지면 실행이 닫힐 때까지 그대로다
   */
  readOnlyAfterWork?: boolean;
  startedMs: number;
  /**
   * 통과한 턴 끝의 저장이 실제로 만든 커밋의 sha(ADR-212, S14). 커밋이 HEAD에 올라간 순간 `commit()`이 알려 준다. 저장 뒤 아래 단계가 던졌을 때
   * "이 저장이 남긴 체크포인트"를 이 값으로만 알아본다: HEAD 위에 쌓인 아무 커밋(훅 없이 뜬 CLI가 만든 것 등)을 검증한 체크포인트로 받아들이지 않는다
   */
  committedSha?: string;
  /** 게이트가 센 실패 횟수를 읽는 자리. 게이트를 만든 뒤에 채운다(ADR-212, S12). 게이트 밖 사유로 돌려보낸 횟수와 합쳐 상한과 견준다 */
  gate?: VerificationGate;
  /** 샌드박스 켜기와 변경 전 기준. 파일을 바꿀 수 있는 첫 도구나 턴의 끝에서 한 번 만든다(질문만 하는 턴은 샌드박스를 켜지 않는다) */
  verification?: Promise<TerminalVerification>;
  /** 게이트 밖의 이유(다룰 수 없는 경로가 바뀜, 검증하는 동안 파일이 바뀜)로 돌려보낸 횟수 */
  unsettledAttempts: number;
  /**
   * 같은 게이트 실패가 이어지는 정도(#1568). 알림에만 쓴다 — 게이트 판정·돌려보내기·시도 상한은 이 값을 읽지 않는다.
   * 실행마다 새로 시작하므로 새 사람 요청·세션 멈춤·실행 닫힘이 곧 초기화다. 통과하면 지운다
   */
  gateRepeat?: GateRepeatState;
  /**
   * 턴 끝 검증의 시간 상한이 지났을 때 서는 신호(ADR-217, N8). Stop 훅은 상한(`AGENT_HOOK_EVENTS.stop`)에 닿으면 CLI가 답을 버리고 턴을 끝낸다. 그 뒤 끝난 검사가 체크포인트를 남기지 않도록
   * 상한보다 먼저 이 신호를 세우고 실행을 실패로 닫는다. 한 번 서면 이 실행에서는 꺼지지 않는다(실행은 그대로 닫힌다)
   */
  deadline: AbortController;
  /** 마지막으로 에이전트에게 돌려준 검증 결과. 고치지 않고 CLI가 끝나면 이 사유로 실패를 남긴다 */
  lastFeedback?: string;
  /** 도구 호출과 턴 끝 검증을 한 줄로 세운다 */
  serial: ReturnType<typeof serialQueue>;
  /** 턴 끝 검증이 도는 중이다. 이때 온 취소는 검증이 중단으로 끝나면서 마무리된다 */
  checking: boolean;
  /**
   * 감시가 찾은 위반(관문 파일 변조, 훅 없이 뜬 CLI, 이슈 #695). 검증이 도는 중이면 큐를 기다리지 않고 곧바로 여기 적고,
   * finishTerminalTurn이 시작할 때와 체크포인트를 남기기 직전에 본다. 있으면 통과로 남기지 않고 실패로 닫는다
   */
  violation?: string;
  /**
   * 읽기만 실행이 열릴 때 잡은 작업 복사본의 지문(CheckpointStore.pendingFingerprint). 끝날 때 다시 잡아 다르면 위반이다.
   * 사람이 요청 전에 미리 고쳐 둔 파일은 양쪽에 모두 들어가므로 다르지 않다(오탐하지 않는다)
   */
  readOnlyFingerprint?: string;
  /**
   * 이 실행에 붙은 모델 호출 수(텔레메트리 run_usage 개수, #B5). 터미널 실행의 "턴"이다 — 턴 상한을 이 수로 센다
   */
  modelCalls: number;
  /**
   * 마지막으로 훅 호출이나 텔레메트리가 온 시각(Date.now()). 정체 감시가 이 값과 지금을 견준다.
   * 대화 실행의 startedAt과 달리 실행이 사는 동안 움직인다
   */
  lastActivityMs: number;
  /** 이 실행에서 정체 경고를 이미 한 번 보냈는가. 움직임이 다시 생기면 거짓으로 돌려 다음 정체에 다시 알린다 */
  stallNotified: boolean;
  /** 이 실행에 보낼 수 있는 정체 재촉의 상한(JANGSEUNG_TERMINAL_STALL_NUDGE_MAX). 0이면 꺼짐(기본). 실행을 열 때 읽어 이 실행에만 적용한다 */
  stallNudgeMax: number;
  /** 이 실행에 이미 보낸 정체 재촉 수. 움직임이 다시 생겨도 되돌리지 않는다(상한은 실행마다 센다) */
  stallNudgesSent: number;
  /** 사용 한도에 걸렸을 때 CLI가 이어 가기를 기다릴 수 있는 시간(ms, ADR-385). 0이면 꺼짐(기본). 실행을 열 때 읽어 이 실행에만 적용한다 */
  limitWaitMs: number;
  /** 재촉을 보내기 전 화면 확인이 진행 중이다(같은 재촉을 겹쳐 시작하지 않는다) */
  stallNudgeBusy?: boolean;
  /**
   * CLI가 입력창에 있다는 긍정 신호가 이 실행의 마지막 사건인가(입력 대기 알림 뒤 다른 훅·텔레메트리·요청이 없다). 실행을 열 때 거짓이고,
   * 입력 대기 알림만 참으로 세우며 다른 모든 훅·텔레메트리·요청이 거짓으로 되돌린다. 재촉은 이 값이 참일 때만 보낸다.
   * 스냅샷의 `terminalAttention`은 비춘 값이라 다른 이유로 지워질 수 있어 판단에 쓰지 않는다(권한 창이 떠 있는데 Enter를 보내면 기본 선택이 눌린다)
   */
  cliAtInput: boolean;
  /**
   * 사람의 답을 기다리는 창(권한 확인·되묻기·입력 필요)이 열린 시각(Date.now(), 없으면 열려 있지 않다). 화면의 기다림 표시(`terminalAttention`)와 따로 기록한다:
   * 표시는 다른 알림이 덮거나 훅이 지울 수 있지만 창은 그대로 떠 있을 수 있고, 그 창에 Enter를 보내면 기본 선택(승인)이 눌린다.
   * 풀리는 것은 창이 닫혔다는 확실한 사건뿐이다: 메인 에이전트의 도구 끝 훅(허락받아 돌았거나 거절됨, 열린 지 `TERMINAL_ATTENTION_SETTLE_MS`가 지난 것만),
   * 턴 끝·턴 실패, 사람의 요청. 다른 알림·텔레메트리·입력 대기 알림으로는 풀리지 않는다. 열려 있는 동안 입력 대기 알림은 입력창 신호를 세우지 않는다
   */
  humanPromptAt?: number;
  /** 이 실행을 요청 훅이 아니라 도구 호출이 열었다. 그 도구를 정한 모델 요청은 열린 시각보다 앞서 끝났을 수 있다(ADR-213, U5) */
  openedByTool: boolean;
  /** 이 실행이 열린 시각(Date.now()). 사용량 소식이 끊겼는지 보는 기준이다 */
  openedMs: number;
  /** 이 실행이 열린 뒤 사용량 소식(텔레메트리)을 한 번이라도 받았다(ADR-213, U2) */
  telemetrySeen: boolean;
  /**
   * 이 실행이 열린 뒤 받은 텔레메트리 가운데 읽지 못한 것이 있다: 모델 호출인데 토큰을 알 수 없거나, 본문의 모양이 깨져 호출이 있었는지 알 수 없다(ADR-216).
   * 토큰 한도가 있는 세션은 쓰기를 막는다(턴은 센다). 실행마다 새로 시작한다
   */
  usageIncomplete: boolean;
  /** 이 실행이 열린 뒤 온 쓰기 도구 훅(MCP 도구 포함)의 수. 사용량 소식 없이 이어지면 한도를 볼 수 없다 */
  writeHooks: number;
  /**
   * 한도에 닿아 그 뒤의 쓰기 도구를 거절하는 중이다(#B5). max_turns는 턴 상한에 닿은 것(실행은 열린 채 두고
   * 턴이 끝나기를 기다린다), budget은 세션·사람 토큰 한도에 닿아 실행을 멈추고 되돌리는 중인 것이다
   */
  limitReason?: 'max_turns' | 'budget';
}

function clipText(text: string, limit: number): string {
  return text.length > limit ? `${text.slice(0, limit)}… (${text.length - limit}자 줄임)` : text;
}

/** 훅이 준 도구 입력에서 긴 글(파일 내용 등)을 줄인다. 세션 기록에는 무엇을 했는지만 남기면 된다 */
function clipToolInput(input: unknown, redact: (text: string) => string): Record<string, unknown> {
  if (typeof input !== 'object' || input === null || Array.isArray(input)) return {};
  // 시크릿 값은 자르기 전에 가린다(#1879: 잘린 값은 가림 대상과 맞지 않는다). 가리지 못하면 입력을 싣지 않는다
  let redacted: Record<string, unknown>;
  try {
    redacted = redactToolInput(input, redact) as Record<string, unknown>;
  } catch {
    return {};
  }
  return Object.fromEntries(Object.entries(redacted).map(([key, value]) => [key, typeof value === 'string' ? clipText(value, 2000) : value]));
}

/** 도구 입력을 자르지 않고 가린다(#1879). 가리지 못하면 입력을 싣지 않는다 */
function redactedToolCallInput(input: unknown, redact: (text: string) => string): unknown {
  try {
    return redactToolInput(input, redact);
  } catch {
    return {};
  }
}

/** 도구 입력 안의 모든 글(배열·객체 안 포함)을 가린다(#1879). 이벤트(세션 기록·화면)에 싣는 도구 호출에 쓴다 */
function redactToolInput(value: unknown, redact: (text: string) => string): unknown {
  if (typeof value === 'string') return redact(value);
  if (Array.isArray(value)) return value.map((item) => redactToolInput(item, redact));
  if (typeof value === 'object' && value !== null) return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, redactToolInput(item, redact)]));
  return value;
}

/** 관문의 훅이 가리키는 세션. 멈춘 세션은 받지 않는다(켜다 실패한 세션은 받는다 — 열려 있는 터미널에서 고치는 중일 수 있다) */
function terminalSession(id: string): Session {
  if (!sessionTerminalAllowed()) throw new StudioError(403, terminalClosedMessage());
  const session = requireSession(id);
  if (session.stop.signal.aborted || session.snapshot.status === 'stopped') throw new StudioError(409, '멈춘 세션입니다');
  return session;
}

/** 터미널 세션에 붙는 조율 게시판: CLI에 내줄 도구 목록과, 도구를 부를 때마다 읽는 접근(작업 사이엔 undefined) */
export interface TerminalBoard {
  specs: readonly BoardMcpToolSpec[];
  access: () => BoardAccess | undefined;
}

/**
 * 터미널 세션에 조율 게시판 도구를 붙이거나(board) 뗀다(undefined). CLI는 터미널을 열 때 도구 목록을 읽으므로 터미널을 열기 전에 붙인다.
 * 기본 도구와 이름이 겹치거나 목록 안에서 이름이 겹치면 붙이지 않고 던진다(게시판 도구가 기본 도구를 가리면 샌드박스 경로를 우회한다)
 */
export function setTerminalBoard(id: string, board: TerminalBoard | undefined): void {
  if (board === undefined) {
    // 뗄 때는 세션이 이미 없어도 된다(없으면 붙어 있던 것도 없다)
    const existing = store.sessions.get(id);
    if (existing) existing.terminalBoard = undefined;
    return;
  }
  const session = requireSession(id);
  const taken = new Set(gatewayToolSpecs(session.project).map((spec) => spec.name));
  for (const spec of board.specs) {
    if (taken.has(spec.name)) throw new Error(`게시판 도구 이름이 이미 쓰입니다: ${spec.name}`);
    taken.add(spec.name);
  }
  session.terminalBoard = { specs: [...board.specs], access: board.access };
}

/** 세션 터미널 자리가 아직 살아 있는가. sessionTerminalTarget과 위반 처리기가 같은 기준을 쓴다 */
/**
 * 터미널이 붙어 있어도 되는 세션인가: 멈추기 시작했거나 멈췄으면 아니다.
 * 샌드박스를 켜지 못한(failed) 세션은 살아 있다(#943). 다음 필요(쓰기 도구·게이트·지금 켜기)에 다시 켜 보는 상태이고,
 * 그 사이 CLI는 떠서 사람을 기다린다. 막으면 권한 창에 답할 길이 없다. 쓰기 도구와 게이트는 그대로 샌드박스를 요구하므로
 * 검증 없이 나가는 변경은 생기지 않는다
 */
function terminalSessionAlive(session: Session): boolean {
  return !session.stop.signal.aborted && session.snapshot.status !== 'stopped';
}

/** 터미널 실행 하나 동안 거는 것. `plan`은 명세 파일의 작업에만 있다(#2047) */
export interface TerminalTaskContext {
  writableScope: readonly string[];
  doneTests: readonly TaskCardDone[];
  plan?: PlanTaskChecks;
}

/**
 * 터미널 실행 하나 동안 걸 카드의 쓰기 범위와 완료 검사(#B6a). undefined면 지운다.
 * 처음 걸 때 세션 프로젝트의 원래 workflow를 기억하고, 걸 때마다 원래 값 + 이 카드의 완료 검사로 바꾼다.
 * 세션 프로젝트 객체는 세션마다 따로라 다른 세션에 새지 않는다(createSession의 extraPageChecks와 같은 이유).
 * 게이트는 실행할 때 session.project.spec.workflow를 읽으므로(미리 복사해 두지 않는다) 이 값이 그대로 쓰인다.
 */
export function setTerminalTaskContext(id: string, context: TerminalTaskContext | undefined): void {
  const session = requireSession(id);
  if (context === undefined) {
    if (session.terminalTaskContext) {
      session.project.spec.workflow = session.terminalTaskContext.original;
      session.terminalTaskContext = undefined;
    }
    return;
  }
  const original = session.terminalTaskContext ? session.terminalTaskContext.original : session.project.spec.workflow;
  session.project.spec.workflow = withDoneTests(original, context.doneTests);
  session.terminalTaskContext = { ...context, original };
}

/** 이 실행이 통과하지 못하고 돌려보내질 수 있는 횟수. 명세 파일의 작업은 자기 상한(`max_attempts`)을 쓴다 */
function maxVerifyAttempts(session: Session): number {
  return session.terminalTaskContext?.plan?.maxAttempts ?? TERMINAL_MAX_VERIFY_ATTEMPTS;
}

/**
 * 프로젝트 workflow에 이 카드의 완료 검사를 더한다. required가 명시돼 있고 test가 없으면 review 앞에 test를 넣는다
 * (workflowStages가 하는 것과 같은 규칙 — tests가 있으면 test 단계를 필수로 본다)
 */
function withDoneTests(workflow: LoadedProject['spec']['workflow'], doneTests: readonly TaskCardDone[]): LoadedProject['spec']['workflow'] {
  if (doneTests.length === 0) return workflow;
  const tests = [...(workflow?.tests ?? []), ...doneTests.map((test) => ({ name: test.name, service: test.service, command: [...test.command], maxAttempts: 1 }))];
  const required = workflow?.required;
  let withTest = required;
  if (required && !required.includes('test')) {
    const at = required.indexOf('review');
    withTest = at >= 0 ? [...required.slice(0, at), 'test', ...required.slice(at)] : [...required, 'test'];
  }
  return { ...workflow, tests, ...(withTest ? { required: withTest } : {}) };
}

/**
 * 터미널 도구가 준 파일 경로를 작업 복사본 기준 상대 경로로 바꾼다. 컨테이너 방식은 작업 복사본을 /workspace에
 * 붙이므로 그 아래 경로를 상대 경로로 본다. 이 컴퓨터 방식에서 /workspace/… 는 작업 복사본 밖이다(그대로 두면
 * 아래 isAbsolute 분기가 밖으로 판정해 undefined가 된다). 이 컴퓨터 방식은 작업 복사본의 절대 경로만 받는다.
 * 작업 복사본 밖이면 undefined(허용 목록은 모르면 범위 밖으로 본다)
 */
function terminalRelativePath(file: string, session: Session): string | undefined {
  const value = file.trim();
  if (sessionTerminalMode() === 'container') {
    if (value === '/workspace') return '';
    if (value.startsWith('/workspace/')) return value.slice('/workspace/'.length);
  }
  if (path.isAbsolute(value)) {
    const relative = path.relative(session.snapshot.workDir, value);
    if (relative === '' || (relative !== '..' && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative))) return relative.split(path.sep).join('/');
    return undefined;
  }
  return value;
}

/**
 * 상대 경로가 작업 복사본 밖을 가리키는 링크를 지나지 않는가(#B6a 수정 3). 그 경로(이미 있는 가장 가까운 조상,
 * 파일 자신 포함)를 realpath로 풀어 작업 복사본의 실제 위치(realpath(root)) 밖이면 거짓을 돌려준다.
 * 링크는 문자열 비교로는 범위 안으로 보이지만 그 너머는 작업 복사본 밖이다 — 허용 목록은 모르면 막는다
 */
async function terminalPathConfined(root: string, relative: string): Promise<boolean> {
  const realRoot = await realpath(root).catch(() => root);
  let target = relative;
  for (;;) {
    try {
      const real = await realpath(path.resolve(root, target));
      return real === realRoot || real.startsWith(`${realRoot}${path.sep}`);
    } catch {
      // 아직 없는 경로다. 한 단계 위로 올라가 이미 있는 조상을 본다
      const parent = path.dirname(target);
      if (parent === target || parent === '.') return true;
      target = parent;
    }
  }
}

/**
 * 완료 검사를 서비스에서 돌려 실패한 것들의 이름·사유를 돌려준다. 게이트의 test 단계(`#runTest`)와 같은 exec 경로를 쓴다.
 * 바뀐 파일이 없어 게이트가 test 단계를 돌리지 않을 때 이 함수로 완료 검사만 돌린다(#B6a 수정 2-1·3)
 */
async function runDoneTests(
  sandbox: Session['sandbox'],
  doneTests: readonly TaskCardDone[],
  signal: AbortSignal,
): Promise<Array<{ name: string; detail: string }>> {
  const failures: Array<{ name: string; detail: string }> = [];
  for (const test of doneTests) {
    signal.throwIfAborted();
    let exitCode = -1;
    let output = '';
    try {
      const result = await sandbox.exec(test.service, test.command, { signal });
      exitCode = result.exitCode;
      output = `${result.stdout}\n${result.stderr}`.trim().split('\n').slice(-20).join('\n');
    } catch (error) {
      output = describe(error);
    }
    if (exitCode !== 0) failures.push({ name: test.name, detail: `종료 코드 ${exitCode}${output ? `\n${output}` : ''}` });
  }
  return failures;
}

/**
 * 열려 있는 터미널 실행. 대화 창의 실행이거나, 이미 닫혔거나, 취소를 받아 닫히는 중인 실행이면 없다.
 * 닫히는 중인 실행(되돌리는 동안)은 세션에 걸려 있어 새 요청과 도구 호출을 막지만, 그 실행에 이어 붙이지는 않는다.
 * 열렸는지는 수명 코어가 답한다(ADR-210): 점유가 이 실행의 표이고 단계가 `진행`이며 닫기를 시작하지 않았다. 옛 판정은 `session.run && !settled && !cancel.aborted`였다
 */
function openTerminalRun(session: Session): (ActiveRun & { terminal: TerminalRunState }) | undefined {
  const run = session.run;
  return run?.terminal && terminalRunOpen(session.life, run.ticket) ? (run as ActiveRun & { terminal: TerminalRunState }) : undefined;
}

/** 세션에 걸린 터미널 실행의 표(없으면 0). 코어의 판정이 이 표로 그 실행을 찾는다 */
function terminalTicketOf(session: Session): number {
  return session.run?.terminal ? session.run.ticket : 0;
}

/**
 * 그 세션에 지금 열려 있는 터미널 실행의 id(없으면 undefined). 작업 카드 레인이 비정상 종료 뒤
 * 남아 있는 실행을 찾아 취소할 때 쓴다(#B6a 수정 4). 세션이 없으면(멈춰 기록만 남았으면) 없다
 */
export function openTerminalRunId(id: string): string | undefined {
  const session = store.sessions.get(id);
  return session ? openTerminalRun(session)?.id : undefined;
}

/**
 * JANGSEUNG_TERMINAL_STALL_SECONDS(#B5). 터미널 실행에 이만큼(초) 움직임이 없으면 한 번 알린다. 비었으면 120초,
 * 양의 정수가 아니면 던진다(오타가 조용히 다른 시간이 되지 않게, parseTokenLimit과 같은 태도)
 */
function terminalStallMs(): number {
  const value = readEnv(process.env, 'JANGSEUNG_TERMINAL_STALL_SECONDS')?.trim();
  if (!value) return TERMINAL_STALL_DEFAULT_SECONDS * 1000;
  if (!/^\d+$/.test(value) || Number(value) <= 0) throw new StudioError(500, `JANGSEUNG_TERMINAL_STALL_SECONDS는 양의 정수여야 합니다 (지금 값: ${value})`);
  return Number(value) * 1000;
}

/**
 * JANGSEUNG_TERMINAL_STALL_NUDGE=1(기본 꺼짐)과 JANGSEUNG_TERMINAL_STALL_NUDGE_MAX(기본 1). 켜면 정체가 이어질 때 CLI 입력창에 재촉 글을
 * 한 실행에 이 수만큼만 보낸다. 돌려주는 값이 0이면 꺼진 것이다. 모르는 값은 던진다(오타가 조용히 켜지거나 꺼지지 않게)
 */
function terminalStallNudgeMax(): number {
  const on = readEnv(process.env, 'JANGSEUNG_TERMINAL_STALL_NUDGE')?.trim();
  if (!on || on === '0') return 0;
  if (on !== '1') throw new StudioError(500, `JANGSEUNG_TERMINAL_STALL_NUDGE는 1(켬) 또는 0(끔)이어야 합니다 (지금 값: ${on})`);
  const max = readEnv(process.env, 'JANGSEUNG_TERMINAL_STALL_NUDGE_MAX')?.trim();
  if (!max) return TERMINAL_STALL_NUDGE_DEFAULT_MAX;
  if (!/^\d+$/.test(max) || Number(max) <= 0 || Number(max) > TERMINAL_STALL_NUDGE_LIMIT) {
    throw new StudioError(500, `JANGSEUNG_TERMINAL_STALL_NUDGE_MAX는 1 이상 ${TERMINAL_STALL_NUDGE_LIMIT} 이하의 정수여야 합니다 (지금 값: ${max})`);
  }
  return Number(max);
}

/** 정체 감시 타이머를 세션마다 하나 띄운다. 이미 돌면 그대로 둔다 — 실행이 바뀌어도 하나만 돈다 */
function startTerminalStallWatch(session: Session, stallMs: number): void {
  if (session.terminalStallTimer) return;
  // 주기는 정체 시간의 1/4(최소 1초)다. 정체 시간과 같으면 알림이 최대 두 배 늦는다(ADR-213, U6)
  session.terminalStallTimer = setInterval(() => checkTerminalStall(session, stallMs), stallIntervalMs(stallMs));
  // 이 타이머가 프로세스를 붙잡지 않게 한다(세션이 멈추면 지운다)
  session.terminalStallTimer.unref?.();
}

/** 정체 감시를 멈춘다. 여러 번 불려도 안전하다 */
function stopTerminalStallWatch(session: Session): void {
  if (!session.terminalStallTimer) return;
  clearInterval(session.terminalStallTimer);
  session.terminalStallTimer = undefined;
}

/**
 * 정체 감시 한 회차. 열린 실행이 없으면 타이머를 멈추고, 있으면 마지막 활동이 정체 시간을 넘었는지 본다.
 * 한 번 알린 실행은 움직임이 다시 생기기 전까지 다시 알리지 않는다(stallNotified). 멈추거나 되돌리지 않는다
 */
function checkTerminalStall(session: Session, stallMs: number): void {
  const run = openTerminalRun(session);
  // 한도를 기다리는 실행은 조용한 것이 맞다(ADR-385). 상한은 기다림이 따로 본다
  if (run && limitWaitView(session.snapshot.id)) return;
  // 알릴지·재촉할지는 코어가 정한다(ADR-213, ADR-239). 사람 차례(권한 요청·질문·입력 대기)는 재촉하지 않는 사실로 넘긴다
  const step = decideStall({
    openRun: run !== undefined,
    notified: run?.terminal.stallNotified ?? false,
    idleMs: run ? Date.now() - run.terminal.lastActivityMs : 0,
    stallMs,
    nudgeMax: run?.terminal.stallNudgeMax ?? 0,
    nudgesSent: run?.terminal.stallNudgesSent ?? 0,
    // 사람 차례(권한·질문)는 비춘 값으로도 한 번 더 막는다. 입력 대기(idle_prompt)는 재촉이 겨냥하는 상태라 막지 않는다(입력창 신호는 cliAtInput)
    humanTurn: run?.terminal.humanPromptAt !== undefined || (session.snapshot.terminalAttention !== undefined && session.snapshot.terminalAttention.kind !== 'idle_prompt'),
    cliAtInput: run?.terminal.cliAtInput === true,
  });
  if (step === 'stop') {
    stopTerminalStallWatch(session);
    return;
  }
  if (step === 'nothing' || !run) return;
  if (step === 'nudge') {
    // 화면을 읽는 사이(await) 다음 회차가 같은 재촉을 다시 시작하지 않게 한다
    if (run.terminal.stallNudgeBusy) return;
    run.terminal.stallNudgeBusy = true;
    void sendStallNudge(session, run).then(
      (sent) => {
        run.terminal.stallNudgeBusy = false;
        // 재촉을 보내지 못했으면(CLI가 없다·입력창을 확인하지 못했다·쓰기 실패) 알리기만 하는 길로 간다
        if (!sent) notifyStall(session, run, stallMs);
      },
      () => {
        run.terminal.stallNudgeBusy = false;
        notifyStall(session, run, stallMs);
      },
    );
    return;
  }
  notifyStall(session, run, stallMs);
}

/** 정체를 알리기만 한다(활동 기록과 터미널 경고 줄). 실행이 그 사이 닫혔으면 알리지 않는다 */
function notifyStall(session: Session, run: ActiveRun & { terminal: TerminalRunState }, stallMs: number): void {
  if (openTerminalRun(session) !== run) return;
  run.terminal.stallNotified = true;
  const message = terminalStallMessage(stallMs);
  emit(session, { type: 'agent', runId: run.id, event: { type: 'warning', message } });
  warnSessionTerminal(session.snapshot.id, message);
}

/**
 * 입력창 신호를 거둔다: 입력 대기 알림 말고 다른 무엇이 왔다(도구 훅·권한 요청·질문·텔레메트리·요청·턴 끝·도구 호출). CLI가 다시 움직였거나 창이 떴을 수 있다.
 * 실행이 없으면 아무 일도 하지 않는다. 막는 쪽이라 넓게 부른다
 */
function closeHumanPrompt(id: string, { settled = false }: { settled?: boolean } = {}): void {
  const session = store.sessions.get(id);
  const run = session ? openTerminalRun(session) : undefined;
  if (!run || run.terminal.humanPromptAt === undefined) return;
  // 도구 끝 훅은 창이 뜨기 앞서 시작한 다른 도구의 것일 수 있다(#955와 같다): 연 지 조금 지난 것만 닫힌 것으로 본다
  if (settled && Date.now() - run.terminal.humanPromptAt < TERMINAL_ATTENTION_SETTLE_MS) return;
  run.terminal.humanPromptAt = undefined;
}

function noteTerminalBusy(id: string, { hook = true }: { hook?: boolean } = {}): void {
  const session = store.sessions.get(id);
  const run = session ? openTerminalRun(session) : undefined;
  if (run) run.terminal.cliAtInput = false;
  // 훅이 왔다: CLI가 움직인다는 증거라서 끊겼다는 추정을 거둔다. 텔레메트리는 모아서 늦게 오므로 끊기 앞의 것이 닿을 수 있어 증거로 세지 않는다(ADR-304)
  if (session && hook) noteTerminalHookEvent(session);
}

/** 끊는 키 뒤 훅이 없어야 하는 정착 대기(ms). tty7과 같은 1초 */
const TERMINAL_INTERRUPT_SETTLE_MS = 1_000;

/** 훅이 왔다: 세는 값을 올리고, 기다리던 추정을 취소하고, 이미 건 추정을 지운다(어떤 훅이든, ADR-304) */
function noteTerminalHookEvent(session: Session): void {
  session.terminalHookSeq = (session.terminalHookSeq ?? 0) + 1;
  clearTerminalInferred(session);
}

/** 끊긴 듯함(추정)을 걸어도 되는 실행인가. 사람의 창·입력창 신호·검사 중이면 아니다(그 상태의 Esc는 턴을 끊는 키가 아니거나 창을 닫는 키다) */
function interruptInferable(session: Session, run: ActiveRun & { terminal: TerminalRunState }): boolean {
  if (run.terminal.checking || run.terminal.cliAtInput || run.terminal.humanPromptAt !== undefined) return false;
  const attention = session.snapshot.terminalAttention;
  if (attention !== undefined && attention.kind !== 'idle_prompt') return false;
  return terminalCliKind(session) === 'claude' && sessionTerminalCliAlive(session.snapshot.id);
}

/**
 * 사람이 터미널에 입력을 보냈다(터미널 입력 라우트, desk·studio keys가 닿는 길). 끊는 키(Esc·Ctrl-C)이고 열린 실행이 있으면
 * 1초 안에 훅이 오는지 본다. 오지 않으면 `terminalInferred`를 건다(ADR-304). Claude Code는 사용자 중단으로 멈추면 Stop을 부르지 않는다.
 * 실행을 닫거나 게이트를 돌리거나 되돌리거나 체크포인트를 만들지 않는다: 표시와 기다리기에만 쓴다. 다음 요청의 Stop 훅에서 게이트는 평소처럼 돈다.
 * 서버가 스스로 보내는 끊기(취소·한도 중단)는 이 길을 거치지 않고 실행을 닫는 쪽이 상태를 정리한다
 */
export function noteHumanTerminalInput(id: string, data: string): void {
  const session = store.sessions.get(id);
  const run = session ? openTerminalRun(session) : undefined;
  if (!session || !run) return;
  if (answerablePrompt(session)) return watchPromptAnswer(session, run, isInterruptInput(data));
  if (!isInterruptInput(data) || !interruptInferable(session, run)) return;
  // 앞 끊기의 기다림이 남아 있으면 이 키를 기준으로 다시 센다
  clearTimeout(session.terminalInferTimer);
  const baseline = session.terminalHookSeq ?? 0;
  const runId = run.id;
  const timer = setTimeout(() => {
    if (session.terminalInferTimer === timer) session.terminalInferTimer = undefined;
    if ((session.terminalHookSeq ?? 0) !== baseline) return;
    const open = openTerminalRun(session);
    if (!open || open.id !== runId) return;
    inferInterrupted(session, open);
  }, TERMINAL_INTERRUPT_SETTLE_MS);
  timer.unref?.();
  session.terminalInferTimer = timer;
}

function inferInterrupted(session: Session, run: ActiveRun & { terminal: TerminalRunState }): void {
  if (!interruptInferable(session, run) || session.snapshot.terminalInferred) return;
  const at = new Date().toISOString();
  session.snapshot.terminalInferred = { kind: 'interrupted', at };
  emit(session, { type: 'terminal_inferred', kind: 'interrupted', at });
}

/** 답한 뒤 창이 닫혔는지 화면을 보는 횟수. CLI가 화면을 늦게 다시 그릴 수 있다 */
const PROMPT_ANSWER_CHECKS = 3;

/** 사람의 답을 기다리는 창의 표시가 걸린 claude 세션이면 그 표시 */
function answerablePrompt(session: Session): SessionSnapshot['terminalAttention'] {
  const attention = session.snapshot.terminalAttention;
  if (!attention || !TERMINAL_ATTENTION_ALWAYS.has(attention.kind)) return undefined;
  return terminalCliKind(session) === 'claude' && sessionTerminalCliAlive(session.snapshot.id) ? attention : undefined;
}

/**
 * 권한·되묻기 창이 떠 있을 때 사람이 키를 보냈다(ADR-387). 창에서 거절하면 Claude Code는 턴을 끊고 훅을 부르지 않아, 표시가 다음 요청까지 남는다.
 * 1초 뒤부터 화면을 보고 입력창이 돌아왔으면(창이 닫혔으면) 사람을 기다림 표시를 푼다. 창이 남아 있거나 화면을 읽지 못하면 그대로 둔다.
 * 끊는 키로 닫았고 그 뒤 훅이 없으면 끊긴 듯함도 건다. 다른 키는 허락인지 거절인지 모르므로 걸지 않는다. 터미널에는 아무것도 보내지 않는다
 */
function watchPromptAnswer(session: Session, run: ActiveRun & { terminal: TerminalRunState }, interrupt: boolean): void {
  // 답은 여러 키일 수 있다(방향키와 Enter). 마지막 키부터 다시 센다
  clearTimeout(session.promptAnswerTimer);
  const shown = session.snapshot.terminalAttention;
  const baseline = session.terminalHookSeq ?? 0;
  const arm = (left: number): void => {
    const timer = setTimeout(() => void check(timer, left), TERMINAL_INTERRUPT_SETTLE_MS);
    timer.unref?.();
    session.promptAnswerTimer = timer;
  };
  const check = async (timer: NodeJS.Timeout, left: number): Promise<void> => {
    // 그사이 표시가 풀렸거나 다른 창으로 바뀌었거나 실행이 닫혔거나 새 키가 왔으면 그만둔다. 화면을 읽은 뒤에도 다시 본다
    const same = () => session.promptAnswerTimer === timer && shown !== undefined && session.snapshot.terminalAttention === shown && openTerminalRun(session) === run;
    if (!same()) return;
    const input = await sessionTerminalInputState(session.snapshot.id).catch(() => 'unknown' as const);
    if (!same()) return;
    session.promptAnswerTimer = undefined;
    if (input === 'unknown') {
      if (left > 1) arm(left - 1);
      return;
    }
    run.terminal.humanPromptAt = undefined;
    clearTerminalAttention(session);
    if (interrupt && (session.terminalHookSeq ?? 0) === baseline) inferInterrupted(session, run);
  };
  arm(PROMPT_ANSWER_CHECKS);
}

/** 끊긴 듯함(추정)을 지우고 기다리던 정착 타이머도 거둔다. 없으면 아무 일도 하지 않는다 */
function clearTerminalInferred(session: Session): void {
  clearTimeout(session.terminalInferTimer);
  session.terminalInferTimer = undefined;
  if (!session.snapshot.terminalInferred) return;
  session.snapshot.terminalInferred = undefined;
  emit(session, { type: 'terminal_inferred', at: new Date().toISOString() });
}

/**
 * 정체한 실행의 CLI 입력창에 재촉 글을 한 번 보낸다(ADR-239). 사람이 desk에서 요청을 보내는 길(writeSessionTerminal)과 같다:
 * CLI가 이 글을 받으면 요청 훅(terminalPromptSubmitted)을 거쳐 열린 실행에 이어 붙는다. 보낸 글과 시각은 그 실행의 기록에 남긴다.
 * 보냈으면 참. CLI가 떠 있지 않으면(셸에 글이 들어가면 명령으로 돈다) 보내지 않고 거짓이다. 시도한 것은 쓰기가 실패해도 센다(같은 실패를 되풀이하지 않게)
 */
async function sendStallNudge(session: Session, run: ActiveRun & { terminal: TerminalRunState }): Promise<boolean> {
  run.terminal.stallNudgesSent += 1;
  const text = terminalPasteText(TERMINAL_STALL_NUDGE_TEXT);
  try {
    if (!text || !sessionTerminalCliAlive(session.snapshot.id)) return false;
    // 화면에서 Claude 입력창이 보이고 비어 있을 때만 보낸다(권한·질문 창은 입력창 모양이 없고, 쓰다 만 글은 비어 있지 않다). 읽을 수 없으면(claude가 아닌 CLI·화면 없음) 모른다
    if ((await sessionTerminalInputState(session.snapshot.id)) !== 'empty') return false;
    // 화면을 읽는 사이 상황이 바뀌었을 수 있다: 같은 열린 실행이고 입력창 신호가 그대로이며 사람의 창이 없을 때만 쓴다(쓰기는 이 확인 바로 뒤에 같은 틱에서 한다)
    if (openTerminalRun(session) !== run || !run.terminal.cliAtInput || run.terminal.humanPromptAt !== undefined || (session.snapshot.terminalAttention !== undefined && session.snapshot.terminalAttention.kind !== 'idle_prompt')) return false;
    writeSessionTerminal(session.snapshot.id, `\x1b[200~${text}\x1b[201~`);
    writeSessionTerminal(session.snapshot.id, '\r');
  } catch {
    return false;
  }
  // 재촉에 CLI가 답하지 않아도 정체 시간만큼은 더 기다린 뒤 알린다(바로 뒤 회차가 알림을 내지 않게)
  run.terminal.lastActivityMs = Date.now();
  const at = new Date().toISOString();
  const message = `정체가 이어져 CLI에 재촉 글을 보냈습니다(${at}, ${run.terminal.stallNudgesSent}/${run.terminal.stallNudgeMax}): ${text}`;
  emit(session, { type: 'agent', runId: run.id, event: { type: 'warning', message } });
  warnSessionTerminal(session.snapshot.id, message);
  return true;
}

/**
 * 훅 호출이나 텔레메트리가 왔다: 그 실행의 마지막 활동 시각을 지금으로 옮기고 다음 정체를 다시 알릴 수 있게 한다.
 * 훅이 왔다는 것은 CLI가 다시 움직였다는 뜻이므로, 사람을 기다림 표시(B7)도 함께 푼다
 */
function noteTerminalActivity(session: Session, run: ActiveRun & { terminal: TerminalRunState }, { settled = false }: { settled?: boolean } = {}): void {
  run.terminal.lastActivityMs = Date.now();
  run.terminal.stallNotified = false;
  run.terminal.cliAtInput = false;
  if (settled) clearSettledTerminalAttention(session);
  else clearTerminalAttention(session);
}

/**
 * 사람을 기다림 표시를 걸고 이만큼(ms)은 도구 훅·텔레메트리로 풀지 않는다(#955). 지켜보기 훅은 따로(async) 돌고 텔레메트리는 모아서 오므로,
 * 권한 창 앞의 도구 끝·모델 요청이 창이 뜬 뒤에 닿을 수 있다. 그것으로 풀면 대기가 사라지고 뒤에 온 알림이 무엇을 묻는지를 덮는다(2차 실사용 점검).
 * 사람이 답하는 데는 이보다 오래 걸린다. 새 요청·턴 끝은 그대로 바로 푼다
 */
const TERMINAL_ATTENTION_SETTLE_MS = 1_500;

/** 도구 훅·텔레메트리가 왔다: 기다림 표시가 걸린 지 조금 지났을 때만 푼다(#955) */
function clearSettledTerminalAttention(session: Session): void {
  const attention = session.snapshot.terminalAttention;
  if (!attention) return;
  if (Date.now() - Date.parse(attention.at) < TERMINAL_ATTENTION_SETTLE_MS) return;
  clearTerminalAttention(session);
}

/**
 * 터미널의 CLI가 사람을 기다리기 시작했다(Notification 훅, B7). 스냅샷에 남기고 세션 이벤트로 알린다.
 * 알리기만 하고 판정을 바꾸지 않는다 — 여기서 권한을 대신 허락하거나 CLI의 확인 창을 건너뛰지 않는다
 */
function setTerminalAttention(session: Session, kind: string, message: string): string {
  // 앞 권한의 내용은 새 표시와 맞지 않는다. 권한 표시면 부른 쪽이 새로 넣는다(ADR-386)
  if (session.terminalActivity) clearPermission(session.terminalActivity);
  const at = new Date().toISOString();
  session.snapshot.terminalAttention = { kind, message, at };
  emit(session, { type: 'terminal_attention', kind, message, at });
  return at;
}

/** CLI가 다시 움직였다: 사람을 기다림 표시를 푼다(없으면 아무 일도 하지 않는다) */
function clearTerminalAttention(session: Session): void {
  if (session.terminalActivity) clearPermission(session.terminalActivity);
  if (!session.snapshot.terminalAttention) return;
  session.snapshot.terminalAttention = undefined;
  emit(session, { type: 'terminal_attention', at: new Date().toISOString() });
}

/** 세션·사람 토큰 한도를 이미 넘었으면 그 사유(대화 실행의 409와 같은 문구). 넘지 않았으면 undefined */
function terminalBudgetMessage(session: Session): string | undefined {
  return startLimitMessage(session, session.snapshot.owner);
}

/** 한도에 닿은 실행의 쓰기 도구를 거절할 사유(#B5). 한도에 닿지 않았으면 undefined */
function terminalRunLimitDeny(session: Session, run: ActiveRun & { terminal: TerminalRunState }): string | undefined {
  if (run.terminal.limitReason === 'max_turns') {
    return `[jangseung] 턴 상한(${maxTurnsFor(session.project) ?? 0})에 닿았습니다. 지금까지 한 것을 정리하고 턴을 끝내세요`;
  }
  if (run.terminal.limitReason === 'budget') {
    return `[jangseung] ${limitReason(run, session.snapshot.tokenLimit)} 파일을 바꾸거나 명령을 돌리는 도구를 쓰지 않았습니다. 턴을 끝내세요`;
  }
  return undefined;
}

/**
 * 텔레메트리로 사용량이 더해진 뒤 한도를 본다(#B5). 대화 실행(runPlan의 tokens 처리)과 같은 꼴이다:
 * 턴 상한에 닿았으면 그 실행의 쓰기 도구를 막고(max_turns), 세션·사람 토큰 한도를 넘었으면 그 실행을
 * 멈추고 되돌린다(budget). 한 번 닿으면 다시 보지 않는다.
 */
function checkTerminalLimits(session: Session, run: ActiveRun & { terminal: TerminalRunState }): void {
  const state = run.terminal;
  // 턴 상한 전이는 코어가 정한다(ADR-216). 요청 옵션은 없다 — studio.yaml(workflow.maxTurns)만 본다.
  // budget이 선 뒤에는 턴을 보지 않고, max_turns는 풀리지 않는다. 이미 멈추는 중이거나 토큰 한도로 멈춘 실행은 토큰 한도를 다시 보지 않는다
  const turns = decideTurnLimit({ reason: state.limitReason, maxTurns: maxTurnsFor(session.project), modelCalls: state.modelCalls, aborted: run.cancel.signal.aborted });
  state.limitReason = turns.reason;
  if (!turns.checkBudget) return;
  const limit = session.snapshot.tokenLimit;
  // 대화 실행과 같은 판정이다(ADR-209). 사람 몫 = 파일 합계 − 이 실행이 저장을 마친 몫 + 이 실행 누적: 저장한 몫을 겹쳐 세지 않고(#B5 수정 2), 저장이 끝나지 않은 증가분도 센다
  const verdict = judgeRunLimits({ sessionTokens: totalTokens(session.snapshot.tokens), ...(limit !== undefined ? { sessionLimit: limit } : {}), ...(run.by ? { by: run.by } : {}), ...(run.userLedger ? { ledger: run.userLedger } : {}) });
  if (verdict === 'ok') return;
  run.stopReason = 'budget';
  run.limitKind = verdict;
  state.limitReason = 'budget';
  session.snapshot.cancelling = 'budget';
  markRunCancelling(session, run);
  emit(session, { type: 'run_cancelling', runId: run.id, reason: 'budget' });
  run.cancel.abort(new DOMException(limitAbortMessage(verdict), 'AbortError'));
  // CLI에 하던 일을 멈추라고 알린다(Esc). 실행을 닫는 일은 중단 신호를 듣는 쪽이 한다(cancelRun과 같다)
  interruptSessionTerminal(session.snapshot.id);
}

/**
 * 터미널의 CLI가 보낸 텔레메트리 로그(#726). `api_request`만 꺼내 그 요청이 속한 실행에 붙이고,
 * 실행에 붙든 안 붙든 받은 사용량을 한도 계산에도 더한다(#B5 수정 2차)
 */
async function terminalTelemetry(id: string, body: unknown): Promise<void> {
  const session = terminalSession(id);
  // 본문 해석은 코어가 한다(ADR-216): 모양이 틀린 모델 요청도 한 호출로 세고, 엉뚱한 시각은 받은 시각으로 바꾸고, 읽지 못한 자리는 센다
  const { calls: requests, defects } = modelCallsFromOtlp(body);
  // 호출이 있었는지 알 수 없는 본문은 그 실행의 토큰을 확인할 수 없는 것이다(토큰 한도가 있는 세션만 막는다)
  if (defects > 0) {
    const open = openTerminalRun(session);
    if (open) open.terminal.usageIncomplete = true;
  }
  // 모델 요청이 왔다는 것은 CLI가 다시 움직였다는 뜻이다. 사람을 기다림 표시를 푼다(B7). 모아서 늦게 오므로 걸린 직후에는 풀지 않는다(#955).
  // 도구 훅이 없는 긴 생각도 CLI의 소식이다 — 화면의 마지막 소식 시각을 옮긴다(#955)
  if (requests.length > 0) {
    // 사용량이 흐르는 세션이다(ADR-213, U2): 세션 단위 끊김 표시는 푼다. 앞 실행의 늦은 사용량도 소식이 흐른다는 증거다.
    // 실행의 "소식이 왔다"(telemetrySeen)는 여기서 세우지 않는다. 그 요청이 실제로 붙은 실행에만 세운다(attributeRunUsage, ADR-216)
    session.terminalUsageSilent = undefined;
    // 앞서 사람 몫에 쓰지 못한 것이 있으면, 이번 묶음이 이미 센 것뿐이어도 다시 쓴다(ADR-213, U1)
    flushOwnerUnsaved(session);
    clearSettledTerminalAttention(session);
    noteActivityPing((session.terminalActivity ??= newTerminalActivity()), Date.now());
  }
  // 레코드를 받은 순서대로 처리한다. 사람 몫을 저장한 뒤(await) 저장된 값으로 한도를 판정한다(두 번 세지 않게)
  for (const request of requests) await attributeRunUsage(session, request);
  // Codex는 상태 줄이 없어 응답이 끝날 때마다 그 대화의 기록에서 문맥 숫자만 읽는다(#978)
  if (requests.length > 0 && terminalCliKind(session) === 'codex') await refreshCodexContext(session, requests);
  // 서브에이전트의 시작·끝·활동(#843). 화면의 에이전트 내역에만 쓴다
  const signals = agentSignalsFromOtlp(body);
  if (signals.length > 0) {
    const ledger = (session.agentLedger ??= newAgentLedger());
    const at = Date.now();
    for (const signal of signals) noteAgentSignal(ledger, signal, at);
  }
  // 사용량은 기록에 쌓는 이벤트가 아니므로 내역을 세션 기록에 따로 저장한다(#849). 저장은 모아서 한 번에 한다
  if (requests.length > 0 || signals.length > 0) schedulePersist(session);
}

const codexRollouts = createCodexRolloutReader();

/**
 * Codex 세션 터미널의 문맥(#978). 이 세션 관문으로 들어온 응답 텔레메트리의 대화 id(훅 신뢰 전에도 온다), 없으면 훅이 준 대화 id로
 * 그 대화의 기록 하나만 찾아 숫자만 읽는다. 대화 id를 모르거나 읽지 못하면 앞 값을 지운다(다른 대화의 문맥을 남기지 않는다)
 */
async function refreshCodexContext(session: Session, requests: readonly ApiRequestUsage[]): Promise<void> {
  const remembered = session.terminalConversation?.cli === 'codex' ? session.terminalConversation.id : undefined;
  const thread = requests.findLast((request) => request.sessionId)?.sessionId ?? remembered;
  const activity = (session.terminalActivity ??= newTerminalActivity());
  const home = (await sessionAccount(session.snapshot).catch(() => undefined))?.configDir ?? process.env.CODEX_HOME ?? path.join(homedir(), '.codex');
  const read = thread ? await codexRollouts.readAll(home, thread).catch(() => undefined) : undefined;
  if (read) activity.context = read.context;
  else delete activity.context;
  // 같은 줄의 5시간·주간 한도와 캐시 적중률(#1468). 보여 주는 값이라 읽지 못하면 비운다
  if (read?.usage) activity.usage = read.usage;
  else delete activity.usage;
}

/**
 * 터미널 세션의 메인·서브에이전트 내역(#843). 터미널 사용량을 받은 적이 없으면 없다.
 * 행의 합은 받은 터미널 사용량의 합이다(세션 합계에 더한 것과 같은 요청만 넣는다). 내역은 세션 기록에 함께 저장해 다시 띄워도 이어 센다(#849)
 */
export function sessionTerminalAgents(id: string, pricing: TokenPricing, mainState: TerminalAgentState = 'idle'): TerminalAgentRow[] | undefined {
  // 스튜디오를 다시 띄운 뒤 아직 이어서 열지 않은 세션은 저장된 기록에서 읽는다(#849)
  const live = store.sessions.get(id);
  const ledger = live ? live.agentLedger : restoreAgentLedger(archived.get(id)?.data.agentLedger);
  if (!ledger) return undefined;
  const rows = agentRows(ledger, pricing, mainState);
  return rows.length > 0 ? rows : undefined;
}

/** 세션의 에이전트가 할 수 있는 범위(#843). 기억에 없는 세션(보관된 기록)이면 없다 */
export function sessionCapabilities(id: string): AgentCapabilities | undefined {
  const session = store.sessions.get(id);
  if (!session) return undefined;
  const snapshot = session.snapshot;
  const card = session.terminalTaskContext;
  return capabilitiesOf({
    backend: sessionBackend(snapshot),
    ...(snapshot.modelId ? { model: snapshot.modelId } : {}),
    ...(session.project.spec.workflow?.allowedTools ? { allowedTools: session.project.spec.workflow.allowedTools } : {}),
    ...(snapshot.workspace ? { workspace: snapshot.workspace } : {}),
    ...(card ? { cardScope: card.writableScope } : {}),
    terminal: snapshot.terminal === true,
  });
}

/**
 * 꺼낸 사용량 하나를 처리한다(#B5 수정 2차). 한도 계산과 실행 귀속을 나눈다:
 *  - 한도 계산(세션 합계·사람 몫): 실행에 붙든 안 붙든, 받은 사용량을 받은 순서대로 더한다. 세션 합계는 언제나
 *    더하기로만 바꾼다 — baseTokens에서 다시 계산하면 그 실행이 열린 뒤 늦게 더한 앞 실행의 것을 덮어 버린다.
 *    같은 요청 번호는 한 번만 센다(요청 번호가 없으면 가릴 수 없어 그대로 더한다)
 *  - 실행 귀속(run_usage·실행 합계·턴 수): 지금 규칙 그대로. 붙은 실행이 있을 때만 붙이고, 붙인 것만 기억한다(B3)
 */
async function attributeRunUsage(session: Session, request: ModelCall): Promise<void> {
  const open = openTerminalRun(session);
  const usage: AgentUsage = { inputTokens: request.inputTokens, outputTokens: request.outputTokens, cacheReadTokens: request.cacheReadTokens, cacheWriteTokens: request.cacheWriteTokens };

  // 요청 하나를 어떻게 처리할지는 코어가 정한다(ADR-213): 셀지, 어느 실행에 붙일지, 턴을 셀지, 한도를 볼지. 덜 세는 쪽이 여는 쪽이라 모르면 센다
  const id = request.requestId;
  const hasId = id !== undefined;
  const last = session.terminalRun;
  const startedMs = open ? Date.parse(open.startedAt) : 0;
  const step = decideUsage({
    hasRequestId: hasId,
    counted: hasId && (session.countedUsageIds?.has(id) ?? false),
    attached: hasId && (session.seenUsageIds?.has(id) ?? false),
    openRun: open !== undefined,
    inOpenWindow: open !== undefined && request.at >= startedMs,
    inEarlySlack: open !== undefined && request.at < startedMs && request.at >= startedMs - EARLY_USAGE_MS,
    openedByTool: open?.terminal.openedByTool === true,
    inClosedRun: last !== undefined && request.at >= last.startedMs && request.at <= last.endedMs,
    inClosedLate: last !== undefined && request.at > last.endedMs && request.at <= last.endedMs + LATE_USAGE_MS,
  });

  // 이 요청이 실제로 붙은 실행에만 사용량 소식이 왔다고 표시한다(U2, ADR-216). 앞 실행의 늦은 사용량이 새 실행의 끊김 판정을 끄지 않게 한다
  if (open && step.markSeen) open.terminal.telemetrySeen = true;
  // 토큰을 읽지 못한 호출은 세션 합계에 읽은 것만 더해진다(내려잡은 값). 지금 열린 실행의 토큰 한도는 확인할 수 없다
  if (open && step.count && !request.tokensComplete) open.terminal.usageIncomplete = true;

  // 1) 한도 계산: 붙든 안 붙든 받은 사용량을 모두 세션 합계에 더한다(더하기로만).
  //    같은 요청 번호를 다시 받으면 더하지 않는다(그때 sessionTokens는 undefined가 된다)
  let sessionTokens: AgentUsage | undefined;
  if (step.count) {
    if (hasId) {
      const counted = (session.countedUsageIds ??= new Set());
      counted.add(id);
      if (counted.size > TERMINAL_SEEN_USAGE_LIMIT) counted.delete(counted.values().next().value!);
    }
    sessionTokens = addTokens(session.snapshot.tokens, usage);
    session.snapshot.tokens = sessionTokens;
    // 에이전트 내역(#843)에도 세션 합계와 같은 요청만 넣는다. 그래서 내역의 합이 받은 터미널 사용량과 맞는다
    noteAgentUsage((session.agentLedger ??= newAgentLedger()), request);
    // 사용량 화면의 오늘·최근 7일(#925)에도 같은 요청만 더한다
    spendStore().note({ at: request.at, backend: sessionBackend(session.snapshot), model: request.model, usage, ...(request.costUsd !== undefined ? { costUsd: request.costUsd } : {}) });
  }

  // 2) 실행 귀속: 코어가 정한 실행(열린 실행, 또는 막 닫힌 실행)에 붙인다
  const runId = step.target === 'open' ? open?.id : step.target === 'closed' ? last?.runId : undefined;
  // 붙이기로 한 것만 기억한다. 실행 밖으로 버린 것은 기억하지 않아야 한다 —
  // 지금 기억해 두면 나중에 같은 번호가 맞는 실행 창 안에서 와도 중복으로 보고 놓친다
  if (runId !== undefined && hasId) {
    const seen = (session.seenUsageIds ??= new Set());
    seen.add(id);
    if (seen.size > TERMINAL_SEEN_USAGE_LIMIT) seen.delete(seen.values().next().value!);
  }
  if (runId !== undefined) {
    emit(session, {
      type: 'run_usage',
      runId,
      model: request.model,
      usage,
      ...(request.costUsd !== undefined ? { costUsd: request.costUsd } : {}),
      ...(request.durationMs !== undefined ? { durationMs: request.durationMs } : {}),
    });
    // 알림이 닫기를 건드렸을 수 있으니 열린 실행을 다시 읽는다. 열린 실행에 붙는 것은 그 실행의 합계에도 더해, 닫힐 때 run_finished.usage·metrics에 실리게 한다
    const stillOpenRun = openTerminalRun(session);
    if (step.countTurn && stillOpenRun && runId === stillOpenRun.id) {
      const totals = (stillOpenRun.terminalUsage ??= { usage: { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 }, usageByModel: {}, modelCalls: 0 });
      totals.usage = addTokens(totals.usage, usage);
      totals.usageByModel[request.model] = addTokens(totals.usageByModel[request.model], usage);
      totals.modelCalls += 1;
      // 터미널 실행의 "턴"은 그 실행에 붙은 모델 호출 수다(#B5). 턴 상한과 정체 감시가 이 값을 본다
      stillOpenRun.terminal.modelCalls += 1;
      noteTerminalActivity(session, stillOpenRun, { settled: true });
    }
  }

  // 3) 같은 요청 번호를 다시 받았으면(이미 셌으면) 사람 몫·합계 알림·한도 판정을 건너뛴다
  if (sessionTokens === undefined) return;
  // 사람 몫을 먼저 저장한 뒤 한도를 판정한다(#B5 수정 1·2차). 저장은 이 스레드에서 끝난다. 못 쓴 양은 이 실행의 원장이 세고(ADR-209) 다음에 다시 쓴다(ADR-213). 붙지 않은 것은 세션 주인 몫이다
  chargeTerminalOwnerUsage(session, usage);
  // 화면이 세션 합계를 맞추도록 알린다. 붙은 실행이 있으면 그 실행 id로, 없으면 빈 id로(터미널 화면은 실행별 표시를 쓰지 않는다)
  emit(session, { type: 'tokens', runId: runId ?? '', usage, sessionTokens });
  // 한도를 넘었으면 열린 실행이 있을 때 그 실행을 멈추고 되돌린다. 없으면 다음 요청 시작이 막히는 것으로 충분하다.
  // 사람 몫을 쓰는 사이와 알림 뒤에 실행이 닫혔을 수 있어 열린 실행을 다시 읽는다
  const stillOpen = openTerminalRun(session);
  if (step.checkLimits && stillOpen) checkTerminalLimits(session, stillOpen);
  // 한도 확인 뒤에 단계만 알린다(#1427). 알림이 던져도 위의 확인은 이미 끝났다. 열린 실행이 없으면 사용량은 세션 주인 몫이다
  noteLimitStages(session, stillOpen?.by ?? session.snapshot.owner, stillOpen?.userLedger);
}

/** 터미널 실행의 합계를 run_finished.metrics에 실을 꼴로 만든다. 매 호출은 모델 이름별로만 세고 툴 시간은 재지 않는다 */
export function terminalRunMetrics(run: Pick<ActiveRun, 'terminalUsage'>): RunMetrics {
  return { modelCalls: run.terminalUsage?.modelCalls ?? 0, maxContextTokens: 0, toolMs: 0, gateMs: 0, ...(run.terminalUsage ? { usageByModel: run.terminalUsage.usageByModel } : {}) };
}

/**
 * 감시가 찾은 위반(관문 파일 변조, 훅 없이 뜬 CLI, 이슈 #695)을 처리한다. 활동 기록에 남기고,
 * 열린 실행이 있으면 그 실행을 실패로 닫고 이번 실행의 변경을 되돌린다. 열린 실행이 없거나 이미 닫혔으면
 * 담아 두었다가 그 뒤 처음 끝나는 실행에서 처리한다(finishTerminalTurn).
 */
function terminalViolation(id: string, reason: string): void {
  const session = store.sessions.get(id);
  if (!session) return;
  // 갈 곳은 수명 코어가 정한다(ADR-210). 세션이 멈추는 중이거나 멈췄으면 아무것도 남기지 않는다(담아 둔 위반을 실행할 다음 턴이 없다).
  // 열린 실행이 있으면 그 실행을 닫고, 없거나 닫는 중이면 담아 둔다. 담아 둔 위반은 판정(턴의 끝)을 내는 실행만 가져간다:
  // 취소나 CLI 종료로 닫히는 실행은 판정을 내지 않으므로 가져가지 않고 그다음 실행으로 넘어간다
  const route = violationRoute(session.life, terminalTicketOf(session), terminalSessionAlive(session));
  if (route === 'ignore') return;
  const message = `[jangseung] 검증을 우회할 수 있는 일이 감지되었습니다: ${reason}`;
  const run = route === 'close_open_run' ? openTerminalRun(session) : undefined;
  // 통과한 턴 끝이 체크포인트를 남기는 중이면(실행이 세션에서 떼어져 열린 실행이 아니다) 그 실행의 위반으로 적는다. 담아 두면 통과한 실행이 done으로 닫히고
  // 다음 실행이 엉뚱하게 실패한다. 저장이 끝난 직후 그 실행이 이 위반을 보고 실패로 닫는다(ADR-212, S1)
  const saving = run ? undefined : savingTerminalRun(session);
  if (saving) {
    emit(session, { type: 'agent', runId: saving.id, event: { type: 'warning', message } });
    saving.terminal.violation = reason;
    return;
  }
  if (run) {
    emit(session, { type: 'agent', runId: run.id, event: { type: 'warning', message } });
    // 검증이 도는 중이면 큐를 기다리지 않고 곧바로 표시한다. finishTerminalTurn이 시작할 때와 체크포인트를 남기기 직전에 본다
    run.terminal.violation = reason;
    // 되돌리는 동안에도 실행은 세션에 걸려 있어 다른 요청이 끼어들지 못한다. 이미 닫혔으면 abandonTerminalRun이 아무 일도 하지 않는다
    void run.terminal
      .serial(() => abandonTerminalRun(session, run, { status: 'failed', reason: `[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: ${reason}` }))
      .catch((error: unknown) => console.error('[b-studio] 감지된 위반으로 터미널 실행을 닫지 못했습니다', error));
    return;
  }
  // 열린 실행이 없거나 이미 닫혔다. 그 위반은 그 뒤 처음 끝나는 실행의 것이다
  emit(session, { type: 'notice', text: message, at: new Date().toISOString() });
  session.pendingViolation = reason;
}

/** 체크포인트를 남기는 중인 터미널 실행(S1). 닫기를 시작했거나 다시 열렸으면 없다 */
function savingTerminalRun(session: Session): (ActiveRun & { terminal: TerminalRunState }) | undefined {
  const run = session.terminalSaving;
  // 받아들이는 조건은 코어가 정한다(ADR-217): 있고, 세션의 열린 실행으로 붙어 있지 않고, 닫기를 시작하지 않았다
  return run && savingAccepts(true, session.run === run, terminalRunClosed(session.life, run.ticket)) ? run : undefined;
}

/** 위반 사유로 실행을 실패로 닫고 이번 실행의 변경을 되돌린다. 에이전트에게는 되돌린 결과를 알린다(피드백이 아니다). `kept`는 이미 남긴 체크포인트를 말하는 글(그대로 두었다) */
async function failTerminalRunForViolation(session: Session, run: ActiveRun & { terminal: TerminalRunState }, reason: string, kept?: string): Promise<{ message: string }> {
  const summary = await abandonTerminalRun(session, run, { status: 'failed', reason: `[jangseung] 검증을 우회할 수 있는 일이 감지되어 이 요청을 실패로 닫습니다: ${reason}${kept ? `\n\n${kept}` : ''}` });
  return { message: hookMessage(summary) };
}

/** 지금 터미널의 요청을 받을 수 없으면 그 이유 */
function terminalBusy(session: Session): string | undefined {
  // 판정은 수명 코어가 한다: 올리는 중 → 바쁨(대화 창의 요청·보조 작업·터미널의 다른 실행·저장 중) → 멈추는 중·멈춘 세션
  return session.life.claims.terminalBusy();
}

/**
 * 실행 한 건을 연다. 터미널의 요청과 같은 순서로 준비한다: 스튜디오 밖의 수정을 먼저 체크포인트로 남긴다.
 *
 * **점유를 먼저 잡고 그 표 아래에서 준비한다**(ADR-211, P2). 옛 코드는 준비(`relaying`·`realignGitBeforeRun`·`saveLocalEdits`)를 기다린 뒤 점유를 잡아,
 * 기다리는 사이 대화 창의 실행이나 작업이 점유를 잡으면 남의 실행 도중에 Git을 맞추거나 사람의 수정을 "직접 수정"으로 커밋했다. 준비가 실패하면 그 표로 풀고 지금과 같은 글로 거절한다.
 * 열린 실행(`session.run`)은 준비가 끝난 뒤에 붙인다: 준비 중에 붙이면 그 사이 온 다른 훅이 아직 준비되지 않은 실행에 이어 붙는다. 준비 중에 온 다른 훅은 점유가 잡혀 있어 "바쁨"을 본다(닫는 쪽).
 *
 * `fromPrompt`는 사람의 요청(UserPromptSubmit)이 여는 실행인가다. 켜 둔 확인 선언 변경 허용은 그 실행만 가져간다(도구 호출이 연 실행은 가져가지 않는다, P3)
 */
async function beginTerminalRun(
  session: Session,
  request: string,
  { fromPrompt, readOnly = isReadOnlyPrompt(request), via = 'terminal' }: { fromPrompt: boolean; readOnly?: boolean; via?: 'terminal' | 'server' },
): Promise<(ActiveRun & { terminal: TerminalRunState }) | { busy: string }> {
  const id = randomUUID().slice(0, 8);
  const claimed = session.life.claims.beginTerminalRun(id);
  if (typeof claimed !== 'number') return { busy: claimed.busy };
  const ticket = claimed;
  try {
    try {
      await session.relaying;
      // 턴 사이에 끼워 넣은 커밋 위에 스튜디오 밖의 수정을 쌓아 그 커밋을 기억에 넣지 않게, 먼저 기억한 곳에 맞춘다(이슈 #706)
      await realignGitBeforeRun(session);
      // 앞선 stop이 실행을 닫은 뒤 요청 없이 열리는 실행(도구·닫힌 뒤의 stop)이면, 그 사이 바뀐 파일은 사람이 고친 것이 아니라 턴을 이어 간 에이전트가 바꾼 것일 수 있다(#1804):
      // "직접 수정"으로 커밋하지 않고 에이전트 변경으로 기억해 이 실행의 게이트에 넣는다(내 폴더 세션만 뜻이 있다. 막는 쪽: 사람이 그 사이 고친 파일도 게이트로 간다)
      if (session.terminalStopClosed && !fromPrompt) await keepAgentChanges(session);
      const edits = await saveLocalEdits(session);
      if (edits) emit(session, { type: 'local_edits_saved', checkpoint: edits, reason: 'request' });
    } catch (error) {
      // 준비하지 못했다. 이 표로 점유를 풀고(그 사이 멈추기가 비웠거나 다른 점유가 잡혔으면 표가 달라 아무것도 풀지 않는다) 지금과 같은 글로 거절한다
      releaseTicket(session, ticket);
      return { busy: `[jangseung] 스튜디오 밖에서 바꾼 파일을 체크포인트로 남기지 못해 요청을 시작하지 않았습니다: ${describe(error)}` };
    }
    // 정체 감시 주기를 실행을 열기 전에 읽는다(#B5). 값이 잘못됐으면(오타) 실행을 반쯤 열기 전에 던진다
    const stallMs = terminalStallMs();
    const stallNudgeMax = terminalStallNudgeMax();
    const limitWaitMs = terminalLimitWaitMs();
    // 켜 둔 확인 선언 변경 허용은 사람의 요청이 연 만들기 실행 하나가 가져간다. 읽기만은 게이트를 돌리지 않으므로 남겨 두고, 도구 호출이 연 실행은 가져가지 않는다(ADR-164, ADR-211)
    // 여기서 읽은 값은 "가져갈 실행인가"에만 쓴다. 가져가는 값은 기다림(지문·감시 위반)이 끝난 뒤 실행을 붙이는 동기 구간에서 다시 읽는다(#1848):
    // 기다리는 사이 사람이 끈 허용은 가져가지 않고, 기다리는 사이 새로 켠 허용은 다음 요청에 남긴다
    const takesAllow = takesCheckChanges(fromPrompt, readOnly, session.snapshot.allowCheckChangesNext === true);
    const terminal: TerminalRunState = {
      request,
      readOnly,
      // 읽기만 실행이 열리는 순간의 작업 복사본 지문을 지금 잡아 둔다. 끝날 때 다시 잡아 이 실행이 파일을 바꿨는지 가린다
      // (사람이 미리 고쳐 둔 파일은 양쪽 지문에 모두 들어가 오탐하지 않는다)
      ...(readOnly ? { readOnlyFingerprint: await session.checkpoints.pendingFingerprint() } : {}),
      startedMs: performance.now(),
      unsettledAttempts: 0,
      deadline: new AbortController(),
      serial: serialQueue(),
      checking: false,
      // 턴 상한·정체 감시가 보는 값들(#B5). 요청을 여는 순간부터 활동이 시작된 것으로 본다
      modelCalls: 0,
      lastActivityMs: Date.now(),
      stallNotified: false,
      stallNudgeMax,
      stallNudgesSent: 0,
      limitWaitMs,
      cliAtInput: false,
      openedByTool: !fromPrompt,
      openedMs: Date.now(),
      telemetrySeen: false,
      usageIncomplete: false,
      writeHooks: 0,
    };
    // 지금 살아 있는 감시의 위반(앞 실행을 닫은 훅 없는 CLI가 아직 도는 것 등)을 이 실행에도 적는다(N15, ADR-219). 알림은 한 번만 오므로, 이어 열리는 실행이 모르고 통과하지 않게 한다.
    // 기다림(한 번 더 검사)은 점유를 다시 확인하기 앞에 둔다. 아래에서 열린 실행에 붙이기까지는 기다림이 없다
    const live = await liveWatchViolation(session.snapshot.id);
    // 지문을 기다리는 사이 세션이 멈췄으면(멈추기가 점유를 비웠다) 열지 않는다
    if (!session.life.claims.holds(ticket)) return { busy: '[jangseung] 세션이 중지되어 요청을 시작하지 않았습니다.' };
    // 여기부터 실행을 붙이기까지 기다림이 없다. 켜 둔 허용을 지금 다시 읽어 가져가고 지운다(#1848). 지우는 것은 실행이 열리는 이 구간이다(N2, ADR-215):
    // 열기 전에(위의 기다림 앞에서) 지우면 세션이 멈춰 열지 못할 때 허용이 쓰이지 않은 채 사라진다
    if (takesAllow) {
      if (session.snapshot.allowCheckChangesNext === true) terminal.allowCheckChanges = true;
      session.snapshot.allowCheckChangesNext = undefined;
    }
    const run: ActiveRun & { terminal: TerminalRunState } = {
      id,
      ticket,
      startedAt: new Date().toISOString(),
      cancel: new AbortController(),
      baseTokens: session.snapshot.tokens,
      tokens: { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 },
      by: session.snapshot.owner,
      terminal,
    };
    session.run = run;
    // 새 실행이 열렸다: 이 실행의 턴 끝이 작업 복사본 전체를 본다(실행 전부터 있던 변경도 검증 대상이다). 앞선 stop의 닫힘 표시는 여기서 끝난다(#1804)
    session.terminalStopClosed = undefined;
    if (live !== undefined) {
      // 닫는 것은 턴 끝이다(`fail_violation`): 도구를 쓰기 전에 닫으면 이어지는 도구 호출이 실행을 또 열어 같은 일을 되풀이한다
      terminal.violation = live;
      emit(session, { type: 'agent', runId: run.id, event: { type: 'warning', message: `[jangseung] 검증을 우회할 수 있는 일이 계속되고 있습니다: ${live}` } });
    }
    session.runsStarted = (session.runsStarted ?? 0) + 1;
    mirrorBusy(session);
    // 터미널에서 도는 CLI로 남긴다(#821, #825). 세션의 백엔드가 아니라 실제로 띄운 CLI다
    // 서버가 연 실행(applyServerChanges)은 CLI가 아니라 서버가 쓴다. 화면과 터미널 레인이 CLI의 실행으로 읽지 않게 via를 달리 하고, 백엔드는 대화 실행과 같이 세션의 것을 남긴다
    emit(session, {
      type: 'run_started',
      runId: run.id,
      request,
      by: run.by,
      via,
      at: run.startedAt,
      backend: via === 'server' ? sessionBackend(session.snapshot) : terminalRunBackend(session),
      // "자동"으로 띄운 터미널이면 실제로 띄운 단계를 싣는다(#1842). "자동"이라는 값은 싣지 않는다
      ...(via === 'terminal' && session.terminalAutoLaunch && isAutoModel(session.snapshot.modelId) ? { model: session.terminalAutoLaunch } : {}),
      taskKind: classifyTask(request),
    });
    // 정체 감시를 켠다(#B5). 실행이 닫히거나 세션이 멈추면 타이머도 멈춘다
    startTerminalStallWatch(session, stallMs);
    run.cancel.signal.addEventListener(
      'abort',
      () => {
        // 이미 닫는 중이면(닫기가 이 신호를 끊었다) 할 일이 없다. 검증이 도는 중이면 그 검증이 중단으로 끝나면서 닫는다. 아니면 하던 도구 호출 뒤에 줄을 서서 닫는다
        if (terminalRunClosed(session.life, run.ticket)) return;
        if (!terminal.checking) void terminal.serial(() => abandonTerminalRun(session, run, { status: 'cancelled' })).catch((error: unknown) => console.error('[b-studio] 터미널 실행을 닫지 못했습니다', error));
      },
      { once: true },
    );
    return run;
  } catch (error) {
    // 열지 못했다(정체 감시 주기 오타·지문 계산 실패). 잡은 점유를 그 표로 푼다
    if (session.run?.ticket === ticket) session.run = undefined;
    releaseTicket(session, ticket);
    throw error;
  }
}

/**
 * b-studio 도구를 거치지 않고 바뀐 파일(CLI가 직접 고친 것). 작업 복사본의 상태로 안다.
 * git이 추적하지 않는 생성 파일(studio.yaml 등, ADR-067)도 함께 본다 — 빠지면 확인 선언을 고친 것이 검증 없이 지나간다
 */
async function changesOutsideTools(session: Session): Promise<string[]> {
  return [...new Set([...(await session.checkpoints.pendingFiles()), ...(await session.checkpoints.pendingExcludedFiles())])];
}

/**
 * 통과하지 못한 채 끝나는 실행을 닫는다. 대화 창의 요청(execute)과 같은 규칙이다:
 *  - 이번 실행의 변경을 마지막 체크포인트로 되돌린다. 보관본이 남는다. 서비스도 되돌린 코드로 다시 뜬다
 *  - 샌드박스·도커 쪽 문제로 검증하지 못한 것(platformFailure)은 되돌리지 않는다. 바꾼 코드의 문제가 아니다(트러블슈팅 117)
 *  - 샌드박스를 한 번도 켜지 않은 세션(지연 기동, bootPromise 없음)은 컨테이너가 없어 DB 복원과 서비스 재시작 없이 작업 복사본만 되돌린다.
 *    읽기만 요청은 샌드박스를 켜지 않으므로, 훅을 우회한 변경을 알아보는 때가 바로 이 경우다(트러블슈팅 185)
 *  - 켜는 중이거나 켜지 못한 세션은 되돌리지 않는다. 되돌리는 동안 컨테이너가 같은 파일을 보며 뜰 수 있다. 바뀐 파일이 남는다고 알린다
 * 결과를 말하는 글은 되돌리기가 끝난 뒤에 붙인다. 사유 글(reason)에는 "되돌렸다"를 미리 쓰지 않는다
 * 되돌리는 동안에도 실행은 세션에 걸려 있어(session.run) 다른 요청이 끼어들지 못한다. 한 번만 한다
 */
async function abandonTerminalRun(
  session: Session,
  run: ActiveRun & { terminal: TerminalRunState },
  {
    status,
    reason,
    platformFailure,
    outcomeKnown = false,
  }: {
    status: 'failed' | 'cancelled' | 'error';
    /** 왜 닫는가(사람이 읽을 글). 취소는 정해진 글을 쓴다 */
    reason?: string;
    platformFailure?: string;
    /** 사유 글이 이미 되돌림 결과(보관본으로 남긴 파일 수 등)를 말한다. 요청 사이 Git 맞추기가 되돌린 경우처럼, 덧붙일 결과가 없으면 "바뀐 파일은 없었습니다"를 또 쓰지 않는다 */
    outcomeKnown?: boolean;
  },
): Promise<string> {
  // 판정은 수명 코어가 한다(ADR-210): 닫기를 시작하는 이 순간의 사실로 한 번만 정한다. 이미 닫았으면 아무것도 하지 않는다
  const decision = beginTerminalClose(session.life, run.ticket, {
    kind: 'abandon',
    facts: {
      status,
      stopping: session.stop.signal.aborted,
      platformFailure: Boolean(platformFailure),
      local: session.snapshot.workspace === 'local',
      ready: session.snapshot.status === 'ready',
      booted: session.bootPromise !== undefined,
      hasReason: Boolean(reason),
    },
  });
  if (!decision) return '';
  // 켜는 중이거나 켜지 못해 변경을 되돌리지 않고 닫는다. 그 파일은 사람이 고친 것이 아니라 이 실행이 바꾼 것이다: 다음 요청이 직접 수정으로 커밋하지 않게 기억한다(내 폴더 세션, ADR-218).
  // 점유를 푸는 단계(`finishTerminalClose`) 앞에서 한다 — 푼 뒤에 기억하면 그 사이 온 요청이 먼저 커밋한다
  if (decision.text === 'kept') await keepAgentChanges(session);
  // 부른 쪽에 돌려주는 글. 멈추는 중이면 끝 글은 정해진 글이지만 돌려주는 것은 사유 그대로다
  let summary = reason ?? '';
  let reverted: string[] | undefined;
  let keptDocs: string[] = [];
  let revertError: unknown;
  const cancelled = status === 'cancelled';
  // 되돌리고 그 결과를 모은다. 되돌리기가 던지면 그 이유를 글에 쓴다(예외로 넘기지 않는다)
  const revert = async (hostOnly: boolean): Promise<void> => {
    // 취소하면 게이트나 도구가 다시 띄우던 서비스가 중간에 멈춰 있을 수 있어 준비되지 않은 서비스도 함께 다시 띄운다
    const unsettled = cancelled && !hostOnly ? session.snapshot.services.filter((service) => service.state !== 'ready').map((service) => service.name) : [];
    // 아무것도 바꾸지 않겠다는 약속의 읽기만 요청이 위반으로 닫히면 문서도 되돌린다(N13, ADR-218). 앞선 변경이 있는 실행에 이어 켜진 읽기만은 그렇지 않다
    const readOnly = run.terminal.readOnly && run.terminal.readOnlyAfterWork !== true;
    reverted = await revertRunDetailed(session, run.id, { cancelled, alsoRestart: unsettled, hostOnly, readOnly })
      .then((result) => {
        keptDocs = result.keptDocs;
        return result.files;
      })
      .catch(async (cause: unknown) => {
        revertError = cause;
        console.error('[b-studio] 되돌리기 실패', cause);
        // 되돌리지 못한 변경은 이 실행이 바꾼 것이다. 다음 요청이 직접 수정으로 커밋하지 않게 기억한다(ADR-218)
        await keepAgentChanges(session).catch(() => {});
        return undefined;
      });
    if (reverted && reverted.length > 0) {
      (session.terminalNotes ??= []).push(revertedTerminalNote(run.terminal.request, reverted));
    }
  };
  const actions: CloseActions = {
    revert_run: () => revert(false),
    revert_host_only: () => revert(true),
    notice_platform: () => {
      emit(session, { type: 'notice', text: platformNoticeText(platformFailure), at: new Date().toISOString() });
    },
    // 결과를 말하는 글은 되돌리기가 끝난 뒤에 붙인다. 사유 글(reason)에는 "되돌렸다"를 미리 쓰지 않는다
    build_summary: (text) => {
      summary = closedSummary(text, summary, { outcomeKnown, reverted, keptDocs, revertError, run, tokenLimit: session.snapshot.tokenLimit });
    },
    detach_run: () => detachTerminalRun(session, run),
    announce_run: (endStatus) => {
      // 멈추는 중이면 끝 글은 정해진 글이다(멈추기가 상태를 정리한다)
      const stopped = decision.text === 'stopped';
      announceTerminalRun(session, run, { status: endStatus as 'failed' | 'cancelled' | 'error', summary: stopped ? '세션을 멈췄습니다.' : summary, ...(platformFailure && !stopped ? { platformFailure } : {}) });
    },
  };
  await finishTerminalClose(session, run, actions);
  return summary;
}

/** 통과했거나 바꾼 것 없이 끝난 실행을 닫는다 */
async function settleTerminalRun(
  session: Session,
  run: ActiveRun & { terminal: TerminalRunState },
  finished: Pick<Extract<StudioEvent, { type: 'run_finished' }>, 'status' | 'summary' | 'incomplete' | 'unguardedWrites'>,
): Promise<void> {
  if (!beginTerminalClose(session.life, run.ticket, { kind: 'settle', status: finished.status })) return;
  await finishTerminalClose(session, run, {
    revert_run: () => {},
    revert_host_only: () => {},
    notice_platform: () => {},
    build_summary: () => {},
    detach_run: () => detachTerminalRun(session, run),
    announce_run: () => announceTerminalRun(session, run, finished),
  });
}

/**
 * 닫기를 시작한 뒤의 공통 일: 그 실행의 중단 신호를 끊고(기다리던 훅과 도구가 닫힌 실행에서 허용을 돌려주지 않게) 코어가 정한 순서로 단계를 돈다.
 * 중단 신호는 닫기가 시작된 지금 끊는다. 끊으면 `beginTerminalRun`의 abort 듣개가 다시 닫으려 하지만 이미 닫는 중이라 아무 일도 하지 않는다.
 * 끊는다고 CLI에 Esc를 보내거나 점유 단계를 `취소 중`으로 바꾸지 않는다(그 둘은 화면의 취소와 한도 중단이 직접 한다)
 */
async function finishTerminalClose(session: Session, run: ActiveRun & { terminal: TerminalRunState }, actions: CloseActions): Promise<void> {
  // 닫힌 실행에 "끊긴 듯함(추정)"이 남지 않게 한다(ADR-304)
  clearTerminalInferred(session);
  if (!run.cancel.signal.aborted) run.cancel.abort(new DOMException('요청을 닫았습니다', 'AbortError'));
  await runTerminalClose(session.life, run.ticket, actions, (error, step) => console.error(`[b-studio] 터미널 실행을 닫는 단계(${step})가 실패했습니다`, error));
}

/** 닫는 실행을 세션에서 뗀다(점유는 코어가 이 단계 뒤에 풀고, 끝 알림은 그 뒤에 낸다) */
function detachTerminalRun(session: Session, run: ActiveRun): void {
  if (session.run === run) session.run = undefined;
}

/** 닫힌 실행의 뒷정리를 하고 결과를 알린다. 점유는 코어가 앞 단계 뒤에 이미 풀었다 */
function announceTerminalRun(session: Session, run: ActiveRun & { terminal: TerminalRunState }, finished: Pick<Extract<StudioEvent, { type: 'run_finished' }>, 'status' | 'summary' | 'incomplete' | 'unguardedWrites' | 'platformFailure'>): void {
  // 코어가 점유를 풀었다. 화면용 거울에 옮긴다
  mirrorBusy(session);
  // 실행이 닫혔으면 사람을 기다릴 일도 없다(B7). 실행이 닫힌 뒤의 대기는 사람이 볼 일이 아니다
  clearTerminalAttention(session);
  // 실행이 닫혔으면 정체 감시도 멈춘다. 돌고 있던 타이머가 다음 회차에 스스로 멈추게 두지 않는다
  stopTerminalStallWatch(session);
  // 닫힌 실행의 시작·끝을 남긴다. 내보내기 주기 때문에 실행이 닫힌 뒤 몇 초 안에 도착한 사용량을 여기 붙인다(#726)
  session.terminalRun = { runId: run.id, startedMs: Date.parse(run.startedAt), endedMs: Date.now() };
  // 세션이 멈추는 중이면 stopSession이 상태를 정리한다. 여기서는 끝났다는 알림만 건너뛴다
  if (session.stop.signal.aborted) return;
  recordTerminalObservation(session, run, finished);
  emit(session, runFinishedEvent(session, run, finished, Math.round(performance.now() - run.terminal.startedMs)));
}

/** `run_finished` 이벤트를 만든다(키 순서가 JSON 글자의 순서다. `finished`의 키는 호출한 쪽이 정한 순서이고, 사용·지표·모델·시간·합계·다음 데모가 그 뒤에 온다) */
export function runFinishedEvent(
  session: Pick<Session, 'terminalActivity' | 'snapshot'>,
  run: Pick<ActiveRun, 'id' | 'terminalUsage'>,
  finished: Pick<Extract<StudioEvent, { type: 'run_finished' }>, 'status' | 'summary' | 'incomplete' | 'unguardedWrites' | 'platformFailure'>,
  durationMs: number,
): Extract<StudioEvent, { type: 'run_finished' }> {
  return {
    type: 'run_finished',
    runId: run.id,
    ...finished,
    // CLI가 알려 온 사용량이 있으면 실행 지표와 함께 싣는다(텔레메트리를 못 받았으면 지금처럼 없다)
    ...(run.terminalUsage ? { usage: run.terminalUsage.usage, metrics: terminalRunMetrics(run) } : {}),
    ...observedRunModel(session, run),
    durationMs,
    sessionTokens: session.snapshot.tokens,
    nextDemoRequest: session.snapshot.nextDemoRequest,
    nextDemoQuestion: session.snapshot.nextDemoQuestion,
  };
}

/** 되돌린 실행의 변경을 다음 요청의 에이전트에게 알리는 글(`terminalNotes`에 쌓는다) */
export function revertedTerminalNote(request: string, reverted: readonly string[]): string {
  return `[jangseung] 앞 요청("${clipText(request, 200)}")의 변경은 검증을 통과하지 못했거나 닫혀서 마지막 체크포인트로 되돌렸습니다. 되돌린 파일 ${reverted.length}개: ${reverted.slice(0, 20).join(', ')}${reverted.length > 20 ? ' 외' : ''}. 이 파일을 다루기 전에 다시 읽으세요. 보관본은 jangseung 화면에서 되살릴 수 있습니다.`;
}

/** 샌드박스·도커 쪽 문제로 검증하지 못했을 때 알리는 글 */
export function platformNoticeText(platformFailure: string | undefined): string {
  return `jangseung 쪽(샌드박스·도커) 문제로 검증하지 못했습니다. 바꾼 코드의 문제가 아니라서 변경을 되돌리지 않고 작업 복사본에 그대로 뒀습니다(체크포인트는 남기지 않았습니다). 문제를 해결한 뒤 다음 요청을 보내면 그때 이 변경을 다시 검증합니다: ${platformFailure}`;
}

/**
 * 닫기 글의 갈래(코어가 정한 `CloseText`)마다 요약 글을 만든다. 되돌리기가 끝난 뒤에 결과를 붙인다. 사유 글(summary)에는 "되돌렸다"를 미리 쓰지 않는다
 * (`stopped`·`settled`는 글을 바꾸지 않는다)
 */
export function closedSummary(
  text: string,
  summary: string,
  input: {
    outcomeKnown: boolean;
    reverted: string[] | undefined;
    keptDocs: readonly string[];
    revertError: unknown;
    run: Pick<ActiveRun, 'stopReason' | 'limitKind' | 'by'>;
    tokenLimit: number | undefined;
  },
): string {
  const { outcomeKnown, reverted, keptDocs, revertError, run, tokenLimit } = input;
  if (text === 'platform_kept') return `${summary}\n\n변경은 되돌리지 않았습니다.`.trim();
  if (text === 'kept') return `${summary}\n\n샌드박스가 켜지는 중이거나 켜지지 못해 변경을 되돌리지 못했습니다. 바뀐 파일은 작업 복사본에 그대로 남아 있습니다.`.trim();
  if (text === 'reverted' || text === 'cancelled_report') {
    // 사유가 이미 결과를 말했고(요청 사이 Git 맞추기의 되돌림) 이 되돌리기가 아무것도 찾지 못했으면 "바뀐 파일은 없었습니다"를 덧붙이지 않는다(이슈 #1303)
    if (outcomeKnown && reverted !== undefined && reverted.length === 0 && keptDocs.length === 0) return summary;
    const outcome = !reverted ? `변경을 되돌리지 못했습니다: ${describe(revertError)}` : revertedText(reverted, keptDocs, { restorable: true });
    return text === 'cancelled_report' ? stoppedSummary(run, tokenLimit, reverted, revertError, keptDocs) : `${summary}\n\n${outcome}.`.trim();
  }
  return summary;
}

/**
 * 터미널 실행을 한 모델을 CLI가 알린 값에서 읽는다(#1439). 상태 줄이 알린 메인 모델이 먼저고, 없으면 텔레메트리에 모델이 하나뿐일 때 그것이다.
 * 텔레메트리에 모델이 둘 이상이면(서브에이전트·보조 호출이 섞인다) 어느 것이 메인인지 알 수 없어 비운다. 세션에 정해 둔 모델(`snapshot.modelId`)은
 * CLI에 넘긴 요청일 뿐 실제로 쓴 모델이 아니라서(터미널에서 `/model`로 바꿀 수 있다) 쓰지 않는다. CLI가 보낸 값이라 표시에만 쓴다
 */
export function observedRunModel(session: Pick<Session, 'terminalActivity'>, run: Pick<ActiveRun, 'terminalUsage'>): { model?: string } {
  const reported = session.terminalActivity?.model;
  if (reported) return { model: reported };
  const names = Object.keys(run.terminalUsage?.usageByModel ?? {});
  const only = names.length === 1 ? cleanModelName(names[0]) : undefined;
  return only ? { model: only } : {};
}

/**
 * 닫힌 터미널 실행을 모델 관측(라우터가 읽는 모델별 통과율·시간, ADR-221 덧붙임 4)으로 남긴다. 대화 창 요청의 기록과 같은 뜻만 남긴다:
 *  - 게이트까지 간(파일을 바꾼) 실행만. 답만 한 턴과 읽기만 요청은 품질을 말하지 않는다(읽기만 요청은 파일이 바뀌어도 게이트 없이 되돌리므로 이 조건이 함께 거른다)
 *  - 통과(done)는 passed, 실패(failed)는 바꾼 코드 탓일 때만 not passed. 샌드박스·도커 쪽 실패, 취소, 오류는 모델 품질과 무관해 남기지 않는다
 *  - 모델은 b-studio가 이 세션에 정해 CLI에 넘긴 모델(`snapshot.modelId`)이다. 정하지 않았으면(CLI 기본 모델) 남기지 않는다.
 *    텔레메트리의 모델 이름·토큰·비용은 쓰지 않는다: 세션 안의 CLI(에이전트가 다루는 쪽)가 보내는 값이라, 꾸며 보내면 모든 프로젝트가 함께 읽는 관측에
 *    거짓 근거가 쌓여 다른 세션의 라우팅이 바뀐다(커밋 보안 검토). 통과 여부와 시간은 b-studio가 직접 잰 값이다
 * 관측 파일 오류 때문에 이미 닫힌 실행의 결과를 바꾸지 않는다
 */
function recordTerminalObservation(session: Session, run: ActiveRun & { terminal: TerminalRunState }, finished: Pick<Extract<StudioEvent, { type: 'run_finished' }>, 'status' | 'platformFailure'>): void {
  if (run.terminal.gate === undefined) return;
  const passed = finished.status === 'done' ? true : finished.status === 'failed' && !finished.platformFailure ? false : undefined;
  if (passed === undefined) return;
  const modelId = cliModelOverride(session.snapshot.modelId);
  if (modelId === undefined) return;
  try {
    recordObservation({ modelId, passed, latencyMs: Math.round(performance.now() - run.terminal.startedMs) });
  } catch (error) {
    console.error('[b-studio] 모델 실측 기록을 남기지 못했습니다', error);
  }
}

/** 작업(도구 호출)이 속할 실행. 열려 있으면 그것을, 없으면 새로 연다 — 요청의 시작을 알리는 훅 없이 이어진 턴도 실행으로 잡는다 */
async function terminalRunForWork(session: Session): Promise<(ActiveRun & { terminal: TerminalRunState }) | { busy: string }> {
  const opened = openTerminalRun(session);
  if (opened) return opened;
  const busy = terminalBusy(session);
  if (busy) return { busy };
  return beginTerminalRun(session, session.terminalLabel ?? TERMINAL_FALLBACK_REQUEST, { fromPrompt: false });
}

/** 중단 신호가 오면 기다리던 일을 놓는다(일 자체는 뒤에서 끝난다) */
function untilAborted<T>(signal: AbortSignal, work: Promise<T>): Promise<T> {
  if (signal.aborted) return Promise.reject(signal.reason);
  return new Promise<T>((resolve, reject) => {
    const onAbort = (): void => reject(signal.reason);
    signal.addEventListener('abort', onAbort, { once: true });
    work.then(resolve, reject).finally(() => signal.removeEventListener('abort', onAbort));
  });
}

/**
 * 변경 전 기준을 잡는다: 샌드박스를 켜고, 지금 작업 복사본의 변경을 게이트에 알리고, 계약 기준을 읽어 둔다.
 * 실행마다 한 번이다. 실패하면 버려서 다음 필요 때 다시 해 본다
 */
function terminalVerification(session: Session, run: ActiveRun & { terminal: TerminalRunState }): Promise<TerminalVerification> {
  const state = run.terminal;
  if (state.verification) return state.verification;
  const signal = AbortSignal.any([session.stop.signal, run.cancel.signal, state.deadline.signal]);
  const onEvent = (event: AgentEvent): void => {
    // 토큰은 러너만 낸다(세션 이벤트의 agent 꼴에도 없다). 게이트와 도구가 내는 것만 옮긴다
    if (event.type !== 'tokens') emit(session, { type: 'agent', runId: run.id, event });
  };
  const prepared = (async (): Promise<TerminalVerification> => {
    signal.throwIfAborted();
    await ensureBooted(session);
    const infra = await ensureReadySessionInfra(session, signal);
    if (!infra.ok) throw new Error(infra.reason);
    // 게이트를 만들기 전에 평가 자산의 복사본을 마지막 체크포인트의 판으로 맞춘다(#745). 실패하면 이 실행은 시작하지 않는다
    await syncEvaluationAssetsFromCheckpoint(session);
    // 기준은 서버가 아는 마지막 체크포인트의 문서다(runPlan과 같은 이유, ADR-157)
    const lastCheckpointSha = session.snapshot.checkpoints[0]?.sha;
    const requirementsBaseline = (lastCheckpointSha ? await session.checkpoints.fileAt(REQUIREMENTS_FILE, lastCheckpointSha) : undefined) ?? null;
    const project = session.project;
    const workspace = new Workspace(project.root);
    workspace.beginRun(requirementsBaseline);
    // CLI는 b-studio 도구를 거치지 않고 파일을 고친다. 변경은 작업 복사본의 상태로만 안다.
    //  - 실행 전부터 있던 변경도 검증 대상이다(ADR-131). 게이트가 다룰 수 없는 경로는 처음부터 있었어도 봐주지 않는다:
    //    터미널의 실행은 변경을 되돌리지 않으므로, 봐주면 앞 실행이 남긴 비밀 파일이나 링크가 다음 실행에서 그대로 커밋된다
    //  - 지문은 git이 스테이징할 때의 것을 쓴다. 통과한 뒤 커밋되는 내용이 검증한 내용과 같은지 그대로 견준다
    const tracker = new ChangeTracker(workspace, () => changesOutsideTools(session), { tolerateExisting: false, fingerprint: (files) => session.checkpoints.stagedFingerprints(files) });
    await tracker.sync();
    // 보호 경로 파일을 처음 쓰기 직전에 고정하기 전에 이 추적기로 셸 등 도구 밖 변경을 먼저 옮긴다(Workspace.pinBeforeWrite, 이슈 #992)
    workspace.useOutsideSync(() => tracker.sync());
    const serviceStatus = (event: ServiceStatusEvent): void => onServiceStatus(session, event);
    // 카드 맥락의 완료 검사는 세션 프로젝트에만 덧입혀져 있다. 게이트가 studio.yaml을 다시 읽을 때 디스크의 workflow를
    // 그대로 견주면 완료 검사가 "삭제"로 잡혀 약해진 선언으로 실패한다. 그래서 견주는 시작 값은 덧입히기 전 파일의 workflow를
    // 넘기고, 지금 값은 게이트가 디스크에서 직접 읽는다 — 덧입힌 값을 다시 입혀 읽으면 파일에서 지운 선언이 도로 생겨
    // 약화 판정이 가려진다(#767)
    const declarationBaseline = session.terminalTaskContext ? session.terminalTaskContext.original : undefined;
    const gate = await VerificationGate.create({
      project,
      sandbox: session.sandbox,
      secretFinder: () => gateFindSecrets(session),
      workspace,
      allowBreaking: false,
      maxVerifyAttempts: maxVerifyAttempts(session),
      ...(declarationBaseline ? { declarationBaseline } : {}),
      // 사람이 켜 둔 확인 선언 변경 허용(#916, ADR-164). 켜면 게이트가 시도마다 studio.yaml의 선언을 다시 읽고, 시험 파일의 삭제·건너뛰기 표시도 받아들인다
      ...(state.allowCheckChanges ? { allowCheckChanges: true } : {}),
      baseline: baselineFromCheckpoints(session.checkpoints, () => session.snapshot.checkpoints[0]?.sha),
      // 셸이든 CLI의 내장 도구든 턴 끝의 작업 복사본 차이로 본다(훅을 거치지 않은 변경도 잡힌다)
      testChanges: () => session.checkpoints.pendingTestChanges(),
      fetcher: fetchContract,
      signal,
      onServiceStatus: serviceStatus,
      onEvent,
      saveArtifact: (input) => saveSessionArtifact(session, run.id, input),
    });
    const context: ToolContext = {
      project,
      selfCheck: selfCheckMode(),
      workspace,
      sandbox: session.sandbox,
      fetcher: fetchContract,
      signal,
      onServiceStatus: serviceStatus,
      policy: scopedExecutionPolicy(project, undefined),
      onPolicyDecision: (decision) => onEvent({ type: 'policy', ...decision }),
      toolResults: createToolResultCache(),
    };
    return { workspace, tracker, gate, context, gateTests: project.spec.workflow?.tests ?? [] };
  })();
  state.verification = prepared;
  prepared.catch(() => {
    if (state.verification === prepared) state.verification = undefined;
  });
  return prepared;
}

function noteRestore(session: Session, notice: RestoreNotice): void {
  session.restoreNotice = notice;
  schedulePersist(session);
}

/** 알릴 되돌리기가 있으면 글을 돌려주고 비운다 */
function takeRestoreNotice(session: Session): string | undefined {
  const notice = session.restoreNotice;
  if (!notice) return undefined;
  session.restoreNotice = undefined;
  schedulePersist(session);
  return restoreNoticeText(notice);
}

/** 요청의 시작(UserPromptSubmit 훅) */
async function terminalPromptSubmitted(id: string, input: HookInput): Promise<{ blocked?: string; note?: string }> {
  const session = terminalSession(id);
  // 요청 글의 분류는 코어가 한다(ADR-215): 읽기만·`/` 명령·감싸개를 벗긴 글. 읽기만은 자르기 전의 원문에서 읽는다(자른 글이 아니라)
  const classified = typeof input.prompt === 'string' ? classifyPrompt(input.prompt) : undefined;
  const prompt = classified ? clipText(classified.unwrapped, TERMINAL_REQUEST_LIMIT) : '';
  if (!prompt || !classified) return {};
  // 마지막으로 받은 요청 글을 기억해 둔다. 앞 실행의 검증이 도는 동안 보낸 요청은 그 실행에 이어 붙지만,
  // 실제 작업은 그 실행이 닫힌 뒤에 시작될 수 있다. 그때 새로 여는 실행의 이름이 된다
  session.terminalLabel = prompt;
  noteTurnStarted((session.terminalActivity ??= newTerminalActivity()), Date.now());
  // 판정은 코어가 한다(ADR-211): 열린 실행에 이어 붙임 → 바쁨 → "/" 명령 → 토큰 한도 → 새 실행. 사실은 이 줄에서 한꺼번에 읽는다(사이에 기다림이 없다).
  // 바쁨·토큰 한도는 앞 칸에서 판정이 끝나면 읽지 않던 것이라 앞 칸이 맞지 않을 때만 읽는다(판정은 같다)
  const opened = openTerminalRun(session);
  const busy = opened ? undefined : terminalBusy(session);
  const slash = classified.slashCommand;
  const budget = opened || busy || slash ? undefined : terminalBudgetMessage(session);
  const decision = decidePrompt({
    openRun: opened !== undefined,
    runReadOnly: opened?.terminal.readOnly === true,
    promptReadOnly: classified.readOnly,
    busy: busy !== undefined,
    slash,
    budget: budget !== undefined,
  });
  if (decision.kind === 'attach' && opened) {
    // 앞 요청이 끝나지 않았다(사용자가 도중에 끊고 다시 말했다). 같은 실행에 잇는다 — 변경 전 기준이 그대로 유지된다
    emit(session, { type: 'terminal_prompt', runId: opened.id, text: prompt, at: new Date().toISOString() });
    noteTerminalActivity(session, opened);
    // 읽기만은 켜지기만 한다(위 TerminalRunState.readOnly). 표시 없는 요청이 이어 와도 이 실행에서는 풀리지 않는다
    if (decision.markReadOnly) {
      // 읽기만을 **먼저** 세운다(N1, ADR-215). 아래의 지문·변경 목록 읽기는 기다림이다. 요청 훅의 답을 기다리는 사이 온 쓰기 직전 훅은 그 순간의 `readOnly`를 읽으므로,
      // 기다린 뒤에 세우면 그 사이의 쓰기가 허용된다(여는 쪽). 지문을 읽지 못해도 읽기만은 켜진 채 남고, 턴 끝은 지문이 없으면 확인하지 못한 것으로 닫는다(막는 쪽)
      const wasReadOnly = opened.terminal.readOnly;
      opened.terminal.readOnly = true;
      // 이 실행에 처음 읽기만이 켜지면 그 순간의 작업 복사본 지문을 잡는다(끝날 때 다시 잡아 견준다)
      opened.terminal.readOnlyFingerprint ??= await session.checkpoints.pendingFingerprint();
      // 앞선 변경이 있는 실행에 이어 켜지는가는 켜는 줄에서 읽는다(S6, ADR-212). 이 실행의 지문은 앞서 바뀐 파일을 이미 품었으므로 턴 끝이 읽기만 지름길을 타지 않게 표시한다.
      // 앞선 변경은 쓰기 훅을 지나 검증 상태가 세워진 것만이 아니다: 훅을 거치지 않고 바뀐 파일도 지문에 들어가 "바뀐 것 없음"으로 가려진다.
      // 그래서 작업 복사본에 이미 바뀐 파일이 있어도 표시한다. 읽지 못하면 있는 것으로 본다(지름길 대신 게이트로 간다, 막는 쪽). 표시할지는 코어가 정한다
      if (!wasReadOnly) {
        const changedBefore = await changesOutsideTools(session).then(
          (files) => files.length > 0,
          () => undefined,
        );
        if (readOnlyAfterWork(false, opened.terminal.verification !== undefined, changedBefore)) opened.terminal.readOnlyAfterWork = true;
      }
    }
    // 되돌린 뒤 도구 호출이 먼저 실행을 열었으면 이 요청이 되돌린 뒤의 첫 요청이다
    const attached = [takeRestoreNotice(session), opened.terminal.readOnly || decision.readOnly ? TERMINAL_READ_ONLY_NOTE : undefined].filter(Boolean);
    return attached.length > 0 ? { note: attached.join('\n') } : {};
  }
  // "/"로 시작하는 명령은 CLI 안에서 끝나는 것이 많다(/model, /clear). 실행은 실제로 작업이 시작될 때 연다
  if (decision.kind === 'nothing') return {};
  // 막는 쪽: 바쁨과 토큰 한도는 요청을 거절한다. 여는 것은 `open` 하나뿐이고, 그 밖의 결정(알아보지 못한 것 포함)은 거절이다
  if (decision.kind !== 'open') return { blocked: (decision.kind === 'block' && decision.block === 'budget' ? budget : busy) ?? TERMINAL_UNDECIDED_DENY };
  const run = await beginTerminalRun(session, prompt, { fromPrompt: true, readOnly: classified.readOnly });
  if ('busy' in run) return { blocked: run.busy };
  // CLI가 모르는 채 되돌려진 변경이 있으면 이 요청의 맥락에 덧붙여 알린다(한 번만)
  const notes = session.terminalNotes?.splice(0) ?? [];
  const restored = takeRestoreNotice(session);
  if (restored) notes.push(restored);
  if (run.terminal.readOnly) notes.push(TERMINAL_READ_ONLY_NOTE);
  if (run.terminal.allowCheckChanges) notes.push(TERMINAL_CHECK_CHANGES_NOTE);
  return notes.length > 0 ? { note: notes.join('\n') } : {};
}

/** 확인 선언 변경 허용을 가져간 실행의 CLI에 알리는 글. 모르면 "허용을 켜고 다시 요청해 달라"고 되묻는다 */
const TERMINAL_CHECK_CHANGES_NOTE = TERMINAL_TEXTS.checkChangesNote;

/**
 * 터미널 세션의 다음 요청 하나에서 확인 선언의 변경을 받아들일지 켜고 끈다(#916, ADR-164). 지금 켜져 있는지 돌려준다.
 * 대화 창의 요청 옵션(allowCheckChanges)과 같은 뜻이다. 터미널의 요청은 CLI가 훅으로 알려 와 요청마다 옵션을 실을 자리가 없어,
 * 사람이 미리 켜 두고 그 뒤 처음 시작되는 만들기 실행이 가져간다. 켜는 길(API)은 로컬 토큰이 있는 요청만 받는다(에이전트가 켜지 못하게)
 */
export function setTerminalCheckChanges(id: string, allow: boolean): boolean {
  const session = requireSession(id);
  if (allow) session.snapshot.allowCheckChangesNext = true;
  else session.snapshot.allowCheckChangesNext = undefined;
  schedulePersist(session);
  return session.snapshot.allowCheckChangesNext === true;
}

/** 읽기만 요청에서 에이전트에게 덧붙이는 말. 도구가 거절되는 까닭을 미리 알려 헛돌지 않게 한다 */
const TERMINAL_READ_ONLY_NOTE = TERMINAL_TEXTS.readOnlyNote;
/** 도구를 기다리는 사이 그 실행이 닫혔을 때(위반·취소·CLI 종료·세션 멈춤) 거절하는 말 */
const TERMINAL_RUN_CLOSED_DENY = TERMINAL_TEXTS.runClosedDeny;
/** 판정이 거절했지만 글을 알아보지 못할 때(막는 쪽으로 틀린다) */
const TERMINAL_UNDECIDED_DENY = TERMINAL_TEXTS.undecidedDeny;

/**
 * 파일을 바꿀 수 있는 도구를 쓰기 직전(PreToolUse 훅). 거절하면 화면의 "지금 하는 일"에 거절 까닭을 남긴다(#942) —
 * CLI는 거절된 도구의 끝 훅을 보내지 않을 수 있어, 남기지 않으면 카드가 그 도구를 계속 도는 중으로 보인다
 */
async function terminalToolStarting(id: string, input: HookInput): Promise<{ deny?: string; message?: string }> {
  const result = await terminalToolDecision(id, input);
  if (result.deny) {
    const session = store.sessions.get(id);
    if (session?.terminalActivity) noteToolDenied(session.terminalActivity, input, result.deny, Date.now(), activityRedactor(session));
  }
  return result;
}

/**
 * Command Code 세션의 쓰기 직전 막기(보안 검토, ADR-233). **카드가 없어도** 막는다. 막는 쪽이다(거부 목록):
 * - 슬래시 명령을 실행하는 `run_command`: 턴이 끝나면 사용자가 친 것처럼 `/reload`를 돌려 mod를 다시 불러오게 할 수 있다(설정이 mod를 끈 채로)
 * - `write_file`·`edit_file`·패치로 Command Code의 설정과 mod 자리(`.commandcode`: 작업 폴더·프로젝트 루트·사용자 홈)를 바꾸는 것: `mods.disableAll`·`mods.disabled`로 우리 mod를 끄거나 뒤에 다른 mod를 붙인다.
 *   비교는 파일 시스템 규칙으로 한다(`commandCodeConfigPathBlocked`: 대소문자·유니코드·`..`·겹친 구분자·링크). 파일 도구인데 바꾸는 파일을 알 수 없으면(모르는 열쇠 등) 이 자리를 건드리지 않는다고 말할 수 없어 막는다
 * 셸로 쓰는 경우는 여기서 막지 못한다: mod가 불러와졌다는 신호(session-start)가 시간 안에 오지 않으면 위반으로 닫는 쪽(session-terminal-mod)이 맡는다
 */
async function terminalCommandCodeDeny(session: Session, tool: string, toolInput: unknown): Promise<string | undefined> {
  if (terminalCliKind(session) !== 'commandcode') return undefined;
  if (tool.trim().toLowerCase() === 'run_command') {
    return '[jangseung] run_command(슬래시 명령 실행)는 이 세션에서 쓰지 않습니다. /reload 같은 명령이 jangseung의 훅을 다시 불러오다 빼먹게 할 수 있어 막았습니다. 필요한 명령은 사용자가 터미널에 직접 입력합니다.';
  }
  const files = terminalToolFilePaths('commandcode', tool, toolInput);
  if (files === null) {
    return tool === 'write_file' || tool === 'edit_file' ? `[jangseung] ${tool}이(가) 바꾸는 파일을 알 수 없어 Command Code의 설정(.commandcode)을 건드리지 않는다고 확인하지 못했습니다. 쓰지 않았습니다.` : undefined;
  }
  for (const file of files) {
    if (await commandCodeConfigPathBlocked({ cwd: session.snapshot.workDir, home: process.env.HOME ?? process.env.USERPROFILE, file })) {
      return `[jangseung] ${file}은(는) Command Code의 설정·mod 자리(.commandcode)라 쓰지 않았습니다. 설정이 jangseung의 훅을 끌 수 있어 에이전트는 이 자리를 바꾸지 않습니다.`;
    }
  }
  return undefined;
}

/** OpenCode의 파일 도구(설치된 1.18.33에서 확인, ADR-241). 파일을 바꾸는 도구인데 바꾸는 파일을 알 수 없으면 설정을 건드리지 않는다고 말할 수 없다 */
const OPENCODE_CONFIG_GUARDED_TOOLS: ReadonlySet<string> = new Set(['edit', 'write', 'multiedit', 'apply_patch', 'patch']);

/**
 * OpenCode 세션의 쓰기 직전 막기(ADR-241). **카드가 없어도** 막는다. 막는 쪽이다(거부 목록):
 * `edit`·`write`·패치로 OpenCode의 설정·플러그인 자리(`.opencode` 폴더, `opencode.json(c)`·`tui.json(c)`, 전역 설정 폴더)를 바꾸는 것: 설정이 다른 플러그인을 붙이면 그 플러그인이
 * 우리 훅 뒤에 도구 입력을 바꿔 쓸 수 있다. 비교는 파일 시스템 규칙으로 한다(`openCodeConfigPathBlocked`: 대소문자·유니코드·`..`·겹친 구분자·링크).
 * 파일 도구인데 바꾸는 파일을 알 수 없으면(모르는 열쇠 등) 이 자리를 건드리지 않는다고 말할 수 없어 막는다.
 * 셸로 쓰는 경우는 여기서 막지 못한다: 설정은 OpenCode가 뜰 때 읽으므로 그 뒤의 변경은 다음에 띄울 때 띄우기 전 검사와 플러그인의 설정 확인이 잡는다
 */
async function terminalOpenCodeDeny(session: Session, tool: string, toolInput: unknown): Promise<string | undefined> {
  if (terminalCliKind(session) !== 'opencode') return undefined;
  const files = terminalToolFilePaths('opencode', tool, toolInput);
  if (files === null) {
    return OPENCODE_CONFIG_GUARDED_TOOLS.has(tool) ? `[jangseung] ${tool}이(가) 바꾸는 파일을 알 수 없어 OpenCode의 설정(.opencode·opencode.json)을 건드리지 않는다고 확인하지 못했습니다. 쓰지 않았습니다.` : undefined;
  }
  for (const file of files) {
    if (await openCodeConfigPathBlocked({ cwd: session.snapshot.workDir, home: process.env.HOME ?? process.env.USERPROFILE, xdgConfigHome: process.env.XDG_CONFIG_HOME, file })) {
      return `[jangseung] ${file}은(는) OpenCode의 설정·플러그인 자리라 쓰지 않았습니다. 설정이 다른 플러그인을 붙여 jangseung의 훅을 비켜 갈 수 있어 에이전트는 이 자리를 바꾸지 않습니다.`;
    }
  }
  return undefined;
}

/**
 * Gemini 세션의 쓰기 직전 막기(ADR-242). **카드가 없어도** 막는다. 막는 쪽이다(거부 목록):
 * - `write_file`·`replace`가 Gemini의 설정 자리(`.gemini`: 작업 폴더·위 폴더·사용자 홈)를 바꾸는 것: 작업 폴더의 설정이 `hooksConfig`로 우리 훅을 끄거나 `hooks`로 다른 훅을 더한다.
 *   비교는 파일 시스템 규칙으로 한다(`geminiConfigPathBlocked`: 대소문자·유니코드·`..`·겹친 구분자·링크). 파일 도구인데 바꾸는 파일을 알 수 없으면(모르는 열쇠·NUL·앞의 `@`) 이 자리를 건드리지 않는다고 말할 수 없어 막는다
 * - `replace`가 **글자 그대로의 경로에 없는 상대 경로**를 받은 것: 도구는 그 이름으로 끝나는 파일을 작업 폴더에서 찾아 대신 고친다(`correctPath`). 우리가 본 경로와 고쳐지는 파일이 달라져
 *   쓰기 범위·설정 자리 검사를 비켜 갈 수 있다. 새 파일을 만드는 `replace`(old_string이 빈 글)는 그 길을 타지 않으므로 막지 않는다
 * 셸로 쓰는 경우는 여기서 막지 못한다: 설정은 Gemini가 뜰 때 읽으므로 그 뒤의 변경은 다음에 띄울 때 띄우기 전 검사가 잡고, 훅이 불러와지지 않으면 세션 시작 신호가 오지 않아 시계가 잡는다
 */
async function terminalGeminiDeny(session: Session, tool: string, toolInput: unknown): Promise<string | undefined> {
  if (terminalCliKind(session) !== 'gemini') return undefined;
  const files = terminalToolFilePaths('gemini', tool, toolInput);
  if (files === null) {
    return tool === 'write_file' || tool === 'replace' ? `[jangseung] ${tool}이(가) 바꾸는 파일을 알 수 없어 Gemini의 설정(.gemini)을 건드리지 않는다고 확인하지 못했습니다. 쓰지 않았습니다. file_path만 쓰고 앞에 @를 붙이지 마세요.` : undefined;
  }
  for (const file of files) {
    if (await geminiConfigPathBlocked({ cwd: session.snapshot.workDir, home: process.env.HOME ?? process.env.USERPROFILE, file })) {
      return `[jangseung] ${file}은(는) Gemini의 설정 자리(.gemini)라 쓰지 않았습니다. 설정이 jangseung의 훅을 끄거나 다른 훅을 더할 수 있어 에이전트는 이 자리를 바꾸지 않습니다.`;
    }
  }
  if (tool === 'replace' && files.length === 1) {
    const oldString = typeof toolInput === 'object' && toolInput !== null ? (toolInput as Record<string, unknown>).old_string : undefined;
    const file = files[0]!;
    if (oldString !== '' && !path.isAbsolute(file)) {
      const exists = await stat(path.resolve(session.project.root, file)).then(
        () => true,
        () => false,
      );
      if (!exists) return `[jangseung] ${file}은(는) 작업 폴더에 그 이름의 파일이 없습니다. Gemini가 같은 이름으로 끝나는 다른 파일을 대신 고칠 수 있어 쓰지 않았습니다. 파일의 정확한 경로를 쓰세요.`;
    }
  }
  return undefined;
}

/**
 * Gemini가 일하는 폴더가 세션의 작업 복사본이 아니면 막는다(ADR-242). 훅 입력의 `cwd`는 Gemini가 뜬 폴더다. 다른 폴더에서 띄우면 상대 경로가 우리가 따진 폴더와 다른 곳에 닿고,
 * 카드의 쓰기 범위도 작업 복사본 기준이라 의미가 없다. 막는 쪽이다: 폴더가 없거나 글이 아니거나 읽을 수 없으면(링크를 풀지 못함 등) 같다고 말할 수 없어 막는다.
 * 링크를 푼 실제 경로로 견준다(macOS의 `/tmp`와 `/private/tmp`처럼 글이 달라도 같은 폴더인 경우를 통과시키고, 글이 같아 보여도 다른 폴더인 경우를 막는다)
 */
async function terminalGeminiCwdDeny(session: Session, cwd: unknown): Promise<string | undefined> {
  if (terminalCliKind(session) !== 'gemini') return undefined;
  const refusal = '[jangseung] Gemini가 세션의 작업 복사본이 아닌 폴더에서 일하고 있어 쓰지 않았습니다. 터미널을 연 폴더에서 `gemini`를 다시 띄우세요.';
  if (typeof cwd !== 'string' || cwd.trim() === '') return refusal;
  try {
    const [given, expected] = await Promise.all([realpath(cwd), realpath(session.project.root)]);
    return given === expected ? undefined : refusal;
  } catch {
    return refusal;
  }
}

/**
 * OpenCode가 일하는 폴더가 세션의 작업 복사본이 아니면 막는다(ADR-241). `opencode <프로젝트 경로>`나 `--dir`로 다른 폴더에서 일하면 상대 경로가 우리가 따진 폴더와 다른 곳에 닿고,
 * 카드의 쓰기 범위도 작업 복사본 기준이라 의미가 없다. 막는 쪽이다: 플러그인이 보낸 폴더가 없거나 글이 아니거나 읽을 수 없으면(링크를 풀지 못함 등) 같다고 말할 수 없어 막는다.
 * 링크를 푼 실제 경로로 견준다(macOS의 `/tmp`와 `/private/tmp`처럼 글이 달라도 같은 폴더인 경우를 통과시키고, 글이 같아 보여도 다른 폴더인 경우를 막는다)
 */
async function terminalOpenCodeCwdDeny(session: Session, cwd: unknown): Promise<string | undefined> {
  if (terminalCliKind(session) !== 'opencode') return undefined;
  const refusal = '[jangseung] OpenCode가 세션의 작업 복사본이 아닌 폴더에서 일하고 있어 쓰지 않았습니다. 터미널을 연 폴더에서 `opencode`를 인자 없이(프로젝트 경로·--dir 없이) 다시 띄우세요.';
  if (typeof cwd !== 'string' || cwd.trim() === '') return refusal;
  try {
    const [given, expected] = await Promise.all([realpath(cwd), realpath(session.project.root)]);
    return given === expected ? undefined : refusal;
  } catch {
    return refusal;
  }
}

/** 쓰기 직전 판정에 넘길 "범위 밖" 사유: Command Code·OpenCode·Gemini의 설정 쓰기 막기, 그다음 카드의 쓰기 범위 */
async function terminalWriteScopeDeny(session: Session, tool: string, toolInput: unknown): Promise<string | undefined> {
  return (await terminalCommandCodeDeny(session, tool, toolInput)) ?? (await terminalOpenCodeDeny(session, tool, toolInput)) ?? (await terminalGeminiDeny(session, tool, toolInput)) ?? (await terminalScopeDeny(session, tool, toolInput));
}

/** 카드 실행 맥락의 쓰기 범위를 도구 입력이 벗어나면 그 사유, 아니면 undefined(카드 맥락이 없으면 undefined). 확인하지 못한 경로도 범위 밖이다(허용 목록이라 모르는 값은 막는다) */
async function terminalScopeDeny(session: Session, tool: string, toolInput: unknown): Promise<string | undefined> {
  // 카드 실행 맥락이 있으면 쓰기 범위를 건다(#B6a). 도구 입력의 파일 경로를 작업 복사본 기준 상대 경로로 바꿔 본다.
  // 읽기 도구는 앞에서 이미 통과했다(isReadTool). 경로가 없는 도구(Bash 등)는 턴 끝 검사가 맡는다
  const card = session.terminalTaskContext;
  if (!card) return undefined;
  // 패치 하나가 여러 파일을 바꿀 수 있다. 하나라도 범위 밖이면 도구 전체를 막는다. 경로를 알 수 없으면(null) 범위 밖이다(허용 목록이라 모르는 값은 막는다)
  const files = terminalToolFilePaths(terminalCliKind(session), tool, toolInput);
  if (files === null) return `[jangseung] 이 카드가 쓸 수 있는 경로는 ${card.writableScope.join(', ')}입니다. ${tool}이(가) 바꾸는 파일을 알 수 없어 쓰지 않았습니다.`;
  for (const path0 of files) {
    const relative = terminalRelativePath(path0, session);
    // 범위 안이어도 작업 복사본 밖을 가리키는 링크를 지나면 막는다(링크는 글자로는 안이지만 실제 파일은 밖이다)
    const confined = relative !== undefined && (await terminalPathConfined(session.snapshot.workDir, relative));
    if (relative === undefined || !isInScope(relative, card.writableScope) || !confined) {
      return `[jangseung] 이 카드가 쓸 수 있는 경로는 ${card.writableScope.join(', ')}입니다. ${relative ?? path0}은 범위 밖이라 쓰지 않았습니다.`;
    }
  }
  return undefined;
}

/**
 * 쓰기 직전·MCP 판정에 넘길 사실과, 거절할 때 쓸 글. **마지막 기다림(`await`) 뒤에 한 줄로 읽는다**: 범위 확인(`scope`)은 기다림이 있어 미리 받아 오고, 나머지는 이 함수 안에서 동기로 읽는다.
 * 기다림 앞과 뒤에서 각각 새로 읽는다(옛 코드는 앞에서만 읽었다). 실행이 없으면(바쁨) `run`이 `{ busy }`다
 */
function terminalPreToolFacts(
  session: Session,
  run: (ActiveRun & { terminal: TerminalRunState }) | { busy: string },
  options: { readTool: boolean; scope: string | undefined; signal?: AbortSignal },
): { facts: PreToolFacts; texts: Partial<Record<PreToolDeny, string>> } {
  const budget = terminalBudgetMessage(session);
  const texts: Partial<Record<PreToolDeny, string>> = {};
  if (budget !== undefined) texts.budget = `[jangseung] ${budget}`;
  if ('busy' in run) {
    texts.busy = run.busy;
    return { facts: { readTool: options.readTool, budget: budget !== undefined, gotRun: false, readOnly: false, limit: 'none', outOfScope: options.scope !== undefined, closed: false }, texts };
  }
  const limited = terminalRunLimitDeny(session, run);
  if (limited !== undefined) {
    texts.max_turns = limited;
    texts.run_budget = limited;
  }
  // 한도에 닿지 않았어도 사용량 소식이 끊겼으면 한도를 볼 수 없다: 막는다(ADR-213, U2). 소식이 오면 풀린다
  let limit: TerminalLimit = run.terminal.limitReason ?? 'none';
  if (limit === 'none') {
    const silent = terminalUsageSilent(session, run);
    // 읽지 못한 호출이 있었고 토큰 한도가 있으면 토큰 한도를 확인할 수 없다(ADR-216). 턴만 있는 세션은 센 턴으로 계속 본다
    if (usageUnverifiable(silent, run.terminal.usageIncomplete, tokenLimited(session, run))) {
      limit = 'unknown';
      texts.unknown = silent ? TERMINAL_USAGE_SILENT_DENY : TERMINAL_USAGE_UNREADABLE_DENY;
    }
  }
  if (options.scope !== undefined) texts.out_of_scope = options.scope;
  return {
    facts: {
      readTool: options.readTool,
      budget: budget !== undefined,
      gotRun: true,
      readOnly: run.terminal.readOnly,
      limit,
      outOfScope: options.scope !== undefined,
      // 닫기를 시작했거나 중단 신호가 올랐다(기다리는 사이 위반·취소·CLI 종료·세션 멈춤)
      closed: terminalRunClosed(session.life, run.ticket) || (options.signal?.aborted ?? false) || run.cancel.signal.aborted,
    },
    texts,
  };
}

/** 사용량 소식이 끊겨 한도를 볼 수 없어 막는 글(ADR-213, U2) */
const TERMINAL_USAGE_SILENT_DENY = TERMINAL_TEXTS.usageSilentDeny;

/** 읽지 못한 사용량 기록이 있어 토큰 한도를 확인할 수 없어 막는 글(ADR-216) */
const TERMINAL_USAGE_UNREADABLE_DENY = TERMINAL_TEXTS.usageUnreadableDeny;

/** 이 실행에 토큰 한도(세션 또는 사람)가 걸려 있는가 */
function tokenLimited(session: Session, run: ActiveRun): boolean {
  return session.snapshot.tokenLimit !== undefined || userLimitSetting(run.by) !== undefined;
}

/**
 * 이 실행의 사용량 소식이 끊겼는가(ADR-213, U2). 한도는 사용량이 올 때만 보므로 소식 없이 쓰기만 이어지면 턴 상한도 토큰 한도도 걸리지 않는다.
 * 판정은 코어가 한다. Codex는 소식을 보낸다고 알려져 있지 않아(지원 범위 밖) 건드리지 않는다
 */
function terminalUsageSilent(session: Session, run: ActiveRun & { terminal: TerminalRunState }): boolean {
  const silent =
    decideSilence({
      cliSendsUsage: terminalCliKind(session) === 'claude',
      telemetrySeen: run.terminal.telemetrySeen,
      writeHooks: run.terminal.writeHooks,
      elapsedMs: Date.now() - run.terminal.openedMs,
      silentBefore: session.terminalUsageSilent === true,
    }) === 'silent';
  // 한 번 끊김을 본 세션은 소식이 올 때까지 다음 실행에도 이어 막는다
  if (silent) session.terminalUsageSilent = true;
  return silent;
}

async function terminalToolDecision(id: string, input: HookInput): Promise<{ deny?: string; message?: string }> {
  const session = terminalSession(id);
  const tool = typeof input.tool_name === 'string' ? input.tool_name : '';
  // 훅이 왔다는 것은 CLI가 움직인다는 뜻이다. 도구의 종류와 무관하게 정체 감시의 활동을 갱신한다(#B5)
  const running = openTerminalRun(session);
  if (running) noteTerminalActivity(session, running, { settled: true });
  // 앞 도구가 studio.yaml에 시크릿을 선언했으면 이 도구의 입력부터 가린다(#1879)
  await refreshSessionSecretsIfSpecChanged(session);
  // 화면의 "지금 하는 일"(#920). Codex는 읽기 도구도 이 훅으로 온다(할 일 목록 update_plan 포함)
  noteToolUse((session.terminalActivity ??= newTerminalActivity()), input, Date.now(), activityRedactor(session));
  // 파일을 바꾸지 않는 도구는 기다릴 것이 없다(설정이 걸러 보내지만 여기서도 본다). 열린 것은 이 칸뿐이고 코어도 같은 칸을 허용으로 둔다(`read_tool`). 이름 대조는 코어가 한다(ADR-215)
  // 읽기 도구 표는 그 CLI의 것이다(Command Code의 `read_file`은 claude의 표에 없다). 모르는 이름은 바꾸는 도구다
  const readTool = isReadToolFor(terminalCliKind(session), tool);
  if (readTool) return {};
  // Command Code의 설정 쓰기와 run_command는 카드가 없어도, 실행을 열기 전에 막는다(보안 검토)
  const configDeny =
    (await terminalCommandCodeDeny(session, tool, input.tool_input)) ??
    (await terminalOpenCodeCwdDeny(session, input.cwd)) ??
    (await terminalOpenCodeDeny(session, tool, input.tool_input)) ??
    (await terminalGeminiCwdDeny(session, input.cwd)) ??
    (await terminalGeminiDeny(session, tool, input.tool_input));
  if (configDeny) return { deny: configDeny };
  // 토큰 한도를 이미 넘었으면 새 실행을 열지 않고 막는다(#B5). 실행이 열려 있으면 아래에서 그 실행의 한도로도 막는다.
  // 이 판정은 실행을 열기 전이라 한도 말고는 모르는 사실이 없다(나머지는 허용 쪽 값). 거절만 최종이고 허용은 아래에서 다시 판정한다
  const budgetText = terminalBudgetMessage(session);
  const early = decidePreTool({ readTool, budget: budgetText !== undefined, gotRun: true, readOnly: false, limit: 'none', outOfScope: false, closed: false });
  if (!early.allow) return { deny: pretoolDenyText(early.deny, budgetText !== undefined ? { budget: `[jangseung] ${budgetText}` } : {}) };
  const run = await terminalRunForWork(session);
  // 쓰기 훅을 센다(ADR-213, U2). 사용량 소식 없이 이어지는지 보는 값이다
  if (!('busy' in run)) run.terminal.writeHooks += 1;
  // 앞의 판정(샌드박스를 켤지 말지): 실행을 얻었는가·읽기만·실행 한도·카드 범위를 그 순간의 사실로 본다. 이 판정의 허용은 최종이 아니다
  const before = terminalPreToolFacts(session, run, { readTool, scope: 'busy' in run ? undefined : await terminalWriteScopeDeny(session, tool, input.tool_input) });
  const first = decidePreTool(before.facts);
  if (!first.allow) return { deny: pretoolDenyText(first.deny, before.texts) };
  if ('busy' in run) return { deny: run.busy };
  // b-studio 도구는 도구 서버 쪽에서 호출과 결과를 함께 남긴다
  if (tool && !tool.startsWith('mcp__b-studio__')) emit(session, { type: 'agent', runId: run.id, event: { type: 'tool_call', name: tool, input: clipToolInput(input.tool_input, (text) => session.sandbox.redact(text)) } });
  const signal = AbortSignal.any([session.stop.signal, run.cancel.signal]);
  // 기다림 뒤의 판정: 그 순간의 사실로 다시 읽어 부르고 이 답이 최종이다. 기다리는 사이 [읽기만] 요청이 이어 왔거나 턴 상한에 닿았거나
  // 실행이 닫혔으면(위반·취소·CLI 종료·세션 멈춤) 허용하지 않는다. 닫힌 실행의 쓰기는 되돌린 뒤에 파일을 바꾸는 쓰기다
  const finalDecision = async (): Promise<{ deny: string } | undefined> => {
    const after = terminalPreToolFacts(session, run, { readTool, scope: await terminalWriteScopeDeny(session, tool, input.tool_input), signal });
    const answer = decidePreTool(after.facts);
    return answer.allow ? undefined : { deny: pretoolDenyText(answer.deny, after.texts) };
  };
  try {
    const verification = await untilAborted(signal, terminalVerification(session, run));
    // 켜기가 끝난 직후에 한 번 본다: 이미 거절할 것이면 보호 경로를 고정하지 않는다
    const afterBoot = await finalDecision();
    if (afterBoot) return afterBoot;
    // 이 도구가 바꿀 파일 중 보호 경로의 내용을 이 실행에서 처음 쓰기 직전에 고정한다(이슈 #992). 경로가 없는 도구(Bash 등)로 바뀐 파일은 고정값이 없어
    // 지금처럼 바뀐 것으로 남는다. 고정하지 못해도 도구를 막지 않는다(pinBeforeWrite는 던지지 않는다)
    for (const path0 of terminalToolFilePaths(terminalCliKind(session), tool, input.tool_input) ?? []) {
      const relative = terminalRelativePath(path0, session);
      if (relative !== undefined && relative !== '') await verification.workspace.pinBeforeWrite(relative);
    }
    // 고정하는 사이에도 바뀔 수 있다. 허용은 마지막 기다림 바로 뒤의 이 판정이다
    return (await finalDecision()) ?? {};
  } catch (error) {
    if (signal.aborted) return { deny: TERMINAL_RUN_CLOSED_DENY };
    // 변경 전 기준을 잡지 못했으면 바꾸게 두지 않는다. 두면 그 변경은 기준 없이 바뀐 것이 되어, 나중에 잡는 기준에 섞여 들어간다
    // (계약을 깨는 변경이 "원래 그랬던 것"이 된다). 켜지지 않는 원인이 프로젝트의 파일이면 사람이 터미널의 셸에서 직접 고친다
    const deny = `[jangseung] 샌드박스를 준비하지 못해 파일을 바꿀 수 있는 도구를 막았습니다: ${describe(error)}\n원인을 고친 뒤 다시 시도하세요. 터미널의 셸에서 사람이 직접 고칠 수 있습니다.`;
    emit(session, { type: 'agent', runId: run.id, event: { type: 'warning', message: deny } });
    return { deny };
  }
}

/** b-studio 도구 호출(MCP). 서비스 컨테이너 안에서 돈다 */
async function runTerminalTool(id: string, name: string, args: unknown): Promise<ToolOutcome> {
  let session: Session;
  try {
    session = terminalSession(id);
  } catch (error) {
    return { ok: false, content: describe(error) };
  }
  // 계획이 붙인 게시판 도구는 샌드박스 경로(목록 검사·실행 열기·검증)로 가지 않는다. 게시판은 파일을 바꾸지 않고, 신원은 세션에 묶인 access가 정한다
  const board = session.terminalBoard;
  if (board?.specs.some((spec) => spec.name === name)) {
    if (typeof args !== 'object' || args === null || Array.isArray(args)) return { ok: false, content: `[jangseung] ${name}: 입력이 객체가 아닙니다` };
    const access = board.access();
    if (!access) return { ok: false, content: '[jangseung] 지금 이 레인에서 도는 작업이 없어 게시판을 쓸 수 없습니다' };
    return runBoardMcpTool(name, args as Record<string, unknown>, access);
  }
  // 내주는 도구는 샌드박스가 있어야 도는 것뿐이다. 도구 서버가 이미 목록 밖의 이름을 받지 않지만 여기서도 본다
  // (파일 도구가 이 길로 불리면 변경 추적과 쓰기 직전의 훅을 건너뛴다)
  if (!gatewayToolSpecs(session.project).some((spec) => spec.name === name)) return { ok: false, content: `[jangseung] ${name}: 터미널에 내주지 않는 도구입니다` };
  // 토큰 한도를 이미 넘었으면 새 실행을 열지 않고 막는다(#B5). 실행을 열기 전이라 한도 말고는 모르는 사실이 없다(나머지는 허용 쪽 값). 허용은 아래에서 다시 판정한다
  const budgetText = terminalBudgetMessage(session);
  const early = decidePreTool({ readTool: false, budget: budgetText !== undefined, gotRun: true, readOnly: false, limit: 'none', outOfScope: false, closed: false });
  if (!early.allow) return { ok: false, content: pretoolDenyText(early.deny, budgetText !== undefined ? { budget: `[jangseung] ${budgetText}` } : {}) };
  const run = await terminalRunForWork(session);
  if (!('busy' in run)) {
    noteTerminalActivity(session, run);
    run.terminal.writeHooks += 1;
  }
  // 앞의 판정(샌드박스를 켤지 말지). 쓰기 직전의 훅이 먼저 막지만, 훅을 거치지 않고 이 길로 불려도 읽기만 실행·한도에 닿은 실행에서는 돌리지 않는다(#B5). 이 판정의 허용은 최종이 아니다
  const before = terminalPreToolFacts(session, run, { readTool: false, scope: undefined });
  const first = decidePreTool(before.facts);
  if (!first.allow) return { ok: false, content: pretoolDenyText(first.deny, before.texts) };
  if ('busy' in run) return { ok: false, content: run.busy };
  let verification: TerminalVerification;
  const toolSignal = AbortSignal.any([session.stop.signal, run.cancel.signal]);
  try {
    verification = await untilAborted(toolSignal, terminalVerification(session, run));
  } catch (error) {
    if (toolSignal.aborted) return { ok: false, content: TERMINAL_RUN_CLOSED_DENY };
    return { ok: false, content: `[jangseung] 샌드박스를 쓸 수 없습니다: ${describe(error)}` };
  }
  // 앞 도구가 studio.yaml에 시크릿을 선언했으면 이 도구의 입력·결과부터 가린다(#1879). 줄에 서기 전에 한다(판정과 실행 사이에는 기다림을 두지 않는다)
  await refreshSessionSecretsIfSpecChanged(session);
  return run.terminal.serial(async () => {
    // 줄을 서는 사이까지 기다린 뒤의 판정이 최종이다: 그 순간의 사실로 다시 읽는다. 이 실행이 닫혔거나(앞선 턴 끝이 통과·실패로 닫았다)
    // [읽기만] 요청이 이어 왔거나 턴 상한에 닿았으면 도구를 돌리지 않는다. 이 판정과 도구 실행 사이에는 기다림이 없다
    const after = terminalPreToolFacts(session, run, { readTool: false, scope: undefined, signal: toolSignal });
    const answer = decidePreTool(after.facts);
    if (!answer.allow) return { ok: false, content: pretoolDenyText(answer.deny, after.texts) };
    emit(session, { type: 'agent', runId: run.id, event: { type: 'tool_call', name, input: redactedToolCallInput(args, (text) => session.sandbox.redact(text)) } });
    const outcome = await executeTool(name, args, verification.context);
    emit(session, { type: 'agent', runId: run.id, event: { type: 'tool_result', name, ok: outcome.ok, content: outcome.content, chars: outcome.content.length, rawChars: outcome.rawChars ?? outcome.content.length } });
    return outcome;
  });
}

/** 턴의 끝(Stop 훅). 게이트를 돌려 통과면 체크포인트를 남기고, 실패면 결과를 에이전트에게 돌려준다 */
async function terminalTurnEnded(id: string, input: HookInput): Promise<{ feedback?: string; message?: string }> {
  // 훅이 도착한 시각. 게이트 시간 상한은 여기서부터 센다(CLI는 훅이 도착한 때부터 상한을 센다)
  const arrivedMs = Date.now();
  const session = terminalSession(id);
  // 이 stop이 온 때까지 열린 실행의 수(#1804). 그 뒤에 열린 실행은 이 stop의 턴이 아니다
  const startedAtArrival = session.runsStarted ?? 0;
  await refreshSessionSecretsIfSpecChanged(session);
  // 화면의 "지금 하는 일"을 지우고 마지막 답을 남긴다(#920). 검증 여부와 상관없다
  noteTurnEnded((session.terminalActivity ??= newTerminalActivity()), input, Date.now(), activityRedactor(session));
  const text = typeof input.last_assistant_message === 'string' ? input.last_assistant_message.trim() : '';
  const run = openTerminalRun(session);
  if (run) {
    noteTerminalActivity(session, run);
    const judged = await judgeTerminalTurn(session, run, text, arrivedMs);
    // 줄을 서는 사이 다른 stop이 이 실행을 닫았다(도구 안에서 보낸 stop이 먼저 닫는 경우): 아래에서 닫힌 뒤의 변경을 본다
    if (!judged.closedBefore) return judged.answer;
  }
  return terminalTurnEndedAfterClose(session, text, arrivedMs, startedAtArrival);
}

/**
 * 턴 끝 판정을 실행의 줄에서 돌리고, 이 호출이 실행을 닫았으면 `terminalStopClosed`를 세운다(#1804). 닫혔는지는 줄 안에서 판정 앞뒤로 읽는다:
 * 줄 밖에서 세우면 그 사이 줄에 선 다른 stop이 표시를 보지 못한다
 */
async function judgeTerminalTurn(session: Session, run: ActiveRun & { terminal: TerminalRunState }, text: string, arrivedMs: number): Promise<{ answer: { feedback?: string; message?: string }; closedBefore: boolean }> {
  const judging = run.terminal.serial(async () => {
    const closedBefore = terminalRunClosed(session.life, run.ticket);
    const answer = await finishTerminalTurn(session, run, text, arrivedMs);
    if (!closedBefore && terminalRunClosed(session.life, run.ticket)) {
      const state = run.terminal;
      session.terminalStopClosed = { readOnly: state.readOnly, readOnlyAfterWork: state.readOnlyAfterWork === true, ...(state.readOnlyFingerprint !== undefined ? { readOnlyFingerprint: state.readOnlyFingerprint } : {}) };
    }
    return { answer, closedBefore };
  });
  const judges = (session.terminalStopJudges ??= new Set());
  judges.add(judging);
  try {
    return await judging;
  } finally {
    judges.delete(judging);
  }
}

/**
 * 열린 실행 없이 온 stop(#1804). 이 턴 안에서 앞선 stop이 실행을 닫았다면(`terminalStopClosed`) 그 뒤에 바뀐 파일은 어떤 게이트도 지나지 않았다:
 * 실행을 새로 열어 같은 턴 끝 판정에 넣는다. 닫힌 실행이 읽기만이었으면 그 약속과 처음 지문을 이어받아, 바뀐 것이 있으면 실패로 닫고 되돌린다.
 * 막는 쪽이다: 바뀐 파일을 읽지 못하면 바뀐 것으로 본다. 실행을 열 수 없으면(바쁨) 표시를 남기고 알린다(다음 실행의 게이트가 작업 복사본 전체를 본다)
 */
async function terminalTurnEndedAfterClose(session: Session, text: string, arrivedMs: number, startedAtArrival: number): Promise<{ feedback?: string; message?: string }> {
  // 판정 중인 stop(체크포인트를 남기는 중이라 열린 실행이 아닐 수 있다)이 있으면 끝나기를 기다린다: 그 판정이 세울 표시를 보고 정한다.
  // 다른 까닭으로 줄을 쥔 쪽(도구 호출·취소 닫기)은 기다리지 않는다: 그 닫기는 표시를 세우지 않는다. 기다리는 사이 새로 시작한 판정도 기다린다
  while (session.terminalStopJudges && session.terminalStopJudges.size > 0) await Promise.allSettled([...session.terminalStopJudges]);
  // 기다리는 사이 앞선 판정이 실행을 돌려보내 다시 열렸으면(이 stop이 온 뒤 새로 연 실행이 없다) 그 실행의 턴 끝으로 본다.
  // 이 stop이 온 뒤 새 실행이 열렸으면 그 실행은 다른 턴이다: 건드리지 않는다(그 실행을 붙이며 표시도 지웠고, 그 턴 끝이 작업 복사본 전체를 본다)
  const existing = openTerminalRun(session);
  if (existing) {
    if ((session.runsStarted ?? 0) !== startedAtArrival) return {};
    noteTerminalActivity(session, existing);
    return (await judgeTerminalTurn(session, existing, text, arrivedMs)).answer;
  }
  const closed = session.terminalStopClosed;
  if (!closed) return {};
  const changed = await changesOutsideTools(session).then(
    (files) => files.length > 0,
    () => true,
  );
  if (!changed) {
    session.terminalStopClosed = undefined;
    return {};
  }
  // 표시를 지우는 것은 실행을 붙이는 `beginTerminalRun`이다(그 전에 내 폴더 세션의 바뀐 파일을 에이전트 변경으로 기억한다)
  const run = await beginTerminalRun(session, session.terminalLabel ?? TERMINAL_FALLBACK_REQUEST, { fromPrompt: false, readOnly: closed.readOnly });
  if ('busy' in run) {
    session.terminalStopClosed ??= closed;
    return { message: hookMessage(`[jangseung] 실행을 닫은 뒤 바뀐 파일을 지금 검증하지 못했습니다(${run.busy}). 다음 실행의 검증이 함께 봅니다.`) };
  }
  if (closed.readOnly) {
    // 읽기만 약속은 닫힌 실행이 열린 때의 지문으로 견준다(지금 잡은 지문은 닫힌 뒤의 변경을 품는다). 없으면 확인하지 못한 것으로 닫힌다(막는 쪽)
    run.terminal.readOnlyFingerprint = closed.readOnlyFingerprint;
    if (closed.readOnlyAfterWork) run.terminal.readOnlyAfterWork = true;
  }
  noteTerminalActivity(session, run);
  return (await judgeTerminalTurn(session, run, text, arrivedMs)).answer;
}

/** `applyServerChanges`가 돌려주는 결과. status는 그 실행의 run_finished가 말한 값이다 */
export interface ServerChangesResult {
  runId: string;
  status: string;
  summary: string;
  /** 통과해 새 체크포인트가 남았을 때만 있다 */
  checkpoint?: Checkpoint;
  durationMs?: number;
}

/**
 * 서버가 쓸 경로의 글자 검사(막는 쪽: 모르는 모양은 거절한다). 상대 경로만 받는다 — 절대 경로, `..`·`.`·빈 조각, NUL, 역슬래시는 거절한다.
 * 실제 위치(링크·숨긴 이름·범위)는 이 검사 뒤에 터미널의 쓰기 판단과 작업 공간이 같은 규칙으로 본다
 */
function serverChangePathProblem(file: string): string | undefined {
  if (file === '') return '경로가 비어 있습니다';
  if (file.includes('\0')) return '경로에 NUL이 있습니다';
  if (file.includes('\\')) return '경로에 역슬래시가 있습니다';
  if (file.startsWith('/') || /^[A-Za-z]:/.test(file)) return '절대 경로는 쓸 수 없습니다';
  if (file.split('/').some((part) => part === '' || part === '.' || part === '..')) return '경로에 빈 조각, ., ..이 있습니다';
  // 범위 검사(terminalRelativePath)는 앞뒤 공백을 지운 글로 보고 실제 쓰기는 원문으로 쓴다. 둘이 다르게 읽는 모양은 받지 않는다
  if (file.split('/').some((part) => part !== part.trim())) return '경로 조각 앞뒤에 공백이 있습니다';
  return undefined;
}

/**
 * 서버가 계산한 파일 변경(작업 분해 통합의 레인 결과)을 이 세션의 작업 폴더에 쓰고, 터미널의 턴 끝과 같은 판정(`finishTerminalTurn`)으로 닫는다(ADR-224, #1340).
 * 채팅식 실행 없이 쓴다. 모델도 CLI도 부르지 않는다.
 *
 * 순서: 거절(아무것도 쓰기 전에) → 실행 열기(`fromPrompt: false`라 켜 둔 확인 선언 변경 허용을 가져가지 않는다) → 쓰기 범위 걸기 → 변경 전 기준 잡기 →
 * 파일을 하나도 쓰기 전에 전부 거르기 → 쓰기 → 턴 끝 판정. 재시도(피드백)를 받을 CLI가 없으므로 피드백이 나오면 그 글로 실패로 닫는다.
 * 어떤 길로 돌아가도 이 함수가 연 실행은 닫혀 있다(열린 채 돌아가면 다음 요청이 바쁨으로 막힌다).
 *
 * 막는 쪽이다: 터미널을 연 세션·열린 터미널 실행·감시가 있는 세션·컨테이너 방식은 거절한다(아래 이유). 쓰기 범위(`writableScope`)는 허용 목록이라 빈 목록은 어디에도 쓰지 못한다.
 */
export async function applyServerChanges(
  id: string,
  input: {
    /** 실행 기록에 남는 요청 글 */
    request: string;
    writes: ReadonlyArray<{ path: string; content: string }>;
    deletes: readonly string[];
    /** 허용 목록. 빈 목록이면 어디에도 쓰지 못한다 */
    writableScope: readonly string[];
    /** 합친 결과에서 다시 돌릴 완료 검사(레인 카드의 doneCommand). 게이트의 test 단계에 더해지고 하나라도 실패하면 실패로 닫는다. 없으면 빈 목록 */
    doneTests?: readonly TaskCardDone[];
    /** 명세 파일의 계획: 합친 결과에서도 계약 파일과 나와야 하는 파일을 본다 */
    plan?: PlanTaskChecks;
  },
): Promise<ServerChangesResult> {
  const session = requireSession(id);
  if (!terminalSessionAlive(session)) throw new StudioError(409, '멈춘 세션입니다');
  // 컨테이너 방식의 턴 끝은 검사 동안 에이전트 컨테이너를 멈춘다(`duringAgentContainerPause`). 서버가 쓰는 세션에는 그 컨테이너가 없어 멈추지 못하고 통과할 수 없다.
  // 멈추기를 건너뛰는 예외는 두지 않는다: 이 방식은 거절하고, 부르는 쪽이 따로 정한다
  if (sessionTerminalMode() === 'container') throw new StudioError(409, '컨테이너 방식에서는 서버가 쓴 변경을 터미널 판정으로 검증하지 못합니다');
  // 같은 작업 폴더에 CLI나 사람이 쓸 수 있는 세션은 받지 않는다. 감시(`verifyWatch`)가 없는 터미널은 통과로 읽히므로 이 전제는 여기서 코드로 지킨다
  if (session.terminalOpened === true || hasWatch(id) || openTerminalRun(session) !== undefined) {
    throw new StudioError(409, '터미널을 연 적이 있는 세션에는 서버가 변경을 쓰지 않습니다(같은 작업 폴더에 다른 쪽이 쓸 수 있습니다)');
  }
  // 이미 걸린 카드 맥락을 덮어쓰고 끝에 지우면 그 맥락의 주인이 범위 없이 일하게 된다
  if (session.terminalTaskContext !== undefined) throw new StudioError(409, '이미 쓰기 범위가 걸린 세션입니다');
  if (session.serverApplying === true) throw new StudioError(409, '서버가 이미 이 세션에 변경을 쓰고 있습니다');
  // 위 검사와 이 표 사이에 기다림이 없다. 표가 서 있는 동안 sessionTerminalTarget이 터미널을 열지 않는다
  session.serverApplying = true;

  // 서버가 연 실행은 사람의 요청이 아니다: 켜 둔 확인 선언 변경 허용을 가져가지 않는다
  const finishedEvents: Array<Extract<StudioEvent, { type: 'run_finished' }>> = [];
  const listener: Listener = (event) => {
    if (event.type === 'run_finished') finishedEvents.push(event);
  };
  session.listeners.add(listener);
  let run: (ActiveRun & { terminal: TerminalRunState }) | undefined;
  let head: string | undefined;
  try {
    const opened = await beginTerminalRun(session, input.request, { fromPrompt: false, readOnly: false, via: 'server' });
    // 다른 실행·작업이 잡혀 있다
    if ('busy' in opened) throw new StudioError(409, opened.busy);
    run = opened;
    const opening = opened;
    // 정체 감시는 CLI의 침묵을 알리는 것이다. 서버가 쓰는 실행에는 CLI가 없어 "터미널이 N초 움직이지 않았다"는 잘못된 경고가 된다
    stopTerminalStallWatch(session);
    head = session.snapshot.checkpoints[0]?.sha;
    const fail = async (reason: string): Promise<void> => {
      await opening.terminal.serial(() => abandonTerminalRun(session, opening, { status: 'failed', reason: `[jangseung] ${reason}` }));
    };
    try {
      // 쓰기 범위(허용 목록)를 건다. 턴 끝의 카드 범위 검사(`need_card_scope`)가 도구 밖 변경도 이 범위로 본다. 끝나면 아래 finally가 푼다
      setTerminalTaskContext(id, { writableScope: input.writableScope, doneTests: input.doneTests ?? [], ...(input.plan ? { plan: input.plan } : {}) });
      await opening.terminal.serial(async () => {
        const problem = await writeServerChanges(session, opening, input);
        if (problem !== undefined) {
          await abandonTerminalRun(session, opening, { status: 'failed', reason: `[jangseung] ${problem}` });
          return;
        }
        // 턴 끝 판정. Stop 훅과 같은 함수를 같은 줄(serial) 안에서 부른다
        const verdict = await finishTerminalTurn(session, opening, `서버가 파일 ${input.writes.length}개를 쓰고 ${input.deletes.length}개를 지웠습니다.`, Date.now());
        // 재시도를 요청했다: 되돌릴 CLI가 없다. 기다리지 않고 그 글을 사유로 실패로 닫는다
        if (verdict.feedback !== undefined) await abandonTerminalRun(session, opening, { status: 'failed', reason: `[jangseung] 서버가 쓴 변경이 검증을 통과하지 못했습니다. 되돌려 고칠 에이전트가 없어 다시 시도하지 않고 실패로 닫습니다:\n${clipText(verdict.feedback, 4000)}` });
      });
    } catch (error) {
      // 판정이 던졌다. 열린 채 두지 않는다
      await fail(`서버가 쓴 변경을 검증하지 못했습니다: ${describe(error)}`).catch(() => {});
    }
    // 안전망: 어떤 길로 왔든 닫혀 있어야 한다(이미 닫혔으면 아무 일도 하지 않는다)
    if (!terminalRunClosed(session.life, opening.ticket)) await fail('서버가 쓴 변경의 판정이 실행을 닫지 않아 실패로 닫습니다').catch(() => {});
  } finally {
    session.listeners.delete(listener);
    session.serverApplying = undefined;
    // 맥락은 이 함수가 걸었을 때만 지운다(위에서 이미 걸려 있으면 던졌다)
    if (run) setTerminalTaskContext(id, undefined);
  }
  const finished = finishedEvents.find((event) => event.runId === run!.id);
  const saved = getSnapshot(id)?.checkpoints[0];
  const base = { runId: run.id, ...(finished?.durationMs !== undefined ? { durationMs: finished.durationMs } : {}) };
  // 끝 알림이 없으면(세션이 멈추는 중이면 알리지 않는다) 통과로 읽지 않는다
  if (!finished) return { ...base, status: 'cancelled', summary: '세션이 멈춰 서버가 쓴 변경의 결과를 알 수 없습니다' };
  const checkpoint = finished.status === 'done' && saved !== undefined && saved.sha !== head ? saved : undefined;
  return { ...base, status: finished.status, summary: finished.summary, ...(checkpoint ? { checkpoint } : {}) };
}

/**
 * 통합 S4 수리 전에, 레인 결과를 이 세션의 작업 폴더에 **확정하지 않은 변경**으로 다시 쓴다(ADR-243). 서버가 쓰는 통합 길(`applyServerChanges`)은
 * 게이트가 실패하면 작업 폴더를 되돌리므로, 수리 CLI는 그냥 열면 "합친 결과가 실패했다"는 요청과 맞지 않는 되돌려진 상태에서 시작한다.
 *
 * 이 함수는 게이트를 거치지 않지만 변경을 통과시키지 않는다: 쓴 파일은 체크포인트가 아니라 작업 복사본의 미확정 변경으로 남고,
 * 그 뒤 수리 실행의 턴 끝 판정(`finishTerminalTurn`)이 **실행 전부터 있던 변경도 검증 대상으로** 본다(`terminalVerification`의 `tolerateExisting: false`, ADR-131).
 * 변경 전 기준도 작업 폴더가 아니라 마지막 체크포인트에서 잡는다(`baselineFromCheckpoints`). 그래서 합친 상태가 기준이 되어 계약 깨짐이 가려지지 않고,
 * 쓰기 범위·완료 검사도 그 판정이 건다. 수리가 이 변경을 되돌려 빈 턴으로 끝나면 체크포인트가 새로 남지 않아 부르는 쪽이 통과로 읽지 않는다.
 * 쓰기 전 거름은 `applyServerChanges`와 같다(경로 모양·중복·쓰기 범위·링크·숨긴 이름). 같은 전제(터미널을 연 적이 없는 세션 등)가 아니면 거절한다.
 */
/**
 * 수리 실행의 검증 기준이 작업 폴더에서 읽히는 파일인가(거부 목록). 읽히면 까닭을, 아니면 undefined.
 * 선언 파일(studio.yaml·studio.yml), 보호 경로, 평가 자산(게이트의 `protectedPathsFor`와 같은 두 선언). 이름은 대소문자·유니코드 정규화를 접어 넓게 맞춘다 —
 * 넓게 맞아도 시드가 더 막힐 뿐이다. 프로젝트 하위 폴더 이름이 달라도 걸리도록 파일 이름만 같아도 선언 파일로 본다
 */
function seedBaselineFile(session: Session, file: string): string | undefined {
  const folded = file.normalize('NFC').toLowerCase();
  const base = folded.split('/').pop() ?? folded;
  if (base === 'studio.yaml' || base === 'studio.yml') return '선언 파일(studio.yaml)은 수리 전에 다시 쓰지 않습니다(검증 기준이 작업 폴더에서 읽힙니다)';
  // 게이트의 protectedPathsFor와 같은 두 선언(보호 경로 + 평가 자산)을 합친다
  const workflow = session.project.spec.workflow;
  for (const rule of [...(workflow?.protectedPaths ?? []), ...(workflow?.evaluationAssets ?? [])]) {
    const foldedRule = rule.normalize('NFC').toLowerCase();
    if (isProtectedPath(file, rule) || isProtectedPath(folded, foldedRule)) return `보호 경로·평가 자산(${rule})은 수리 전에 다시 쓰지 않습니다(검증 기준이 작업 폴더에서 읽힙니다)`;
  }
  return undefined;
}

export async function seedServerChanges(
  id: string,
  input: { writes: ReadonlyArray<{ path: string; content: string }>; deletes: readonly string[]; writableScope: readonly string[] },
): Promise<void> {
  const session = requireSession(id);
  if (!terminalSessionAlive(session)) throw new StudioError(409, '멈춘 세션입니다');
  if (sessionTerminalMode() === 'container') throw new StudioError(409, '컨테이너 방식에서는 서버가 변경을 쓰지 못합니다');
  if (session.terminalOpened === true || hasWatch(id) || openTerminalRun(session) !== undefined) {
    throw new StudioError(409, '터미널을 연 적이 있는 세션에는 서버가 변경을 쓰지 않습니다(같은 작업 폴더에 다른 쪽이 쓸 수 있습니다)');
  }
  if (session.terminalTaskContext !== undefined) throw new StudioError(409, '이미 쓰기 범위가 걸린 세션입니다');
  if (session.serverApplying === true) throw new StudioError(409, '서버가 이미 이 세션에 변경을 쓰고 있습니다');
  session.serverApplying = true;
  try {
    // 범위 확인(terminalScopeDeny)이 읽는 맥락을 이 함수 동안만 건다
    setTerminalTaskContext(id, { writableScope: input.writableScope, doneTests: [] });
    try {
      const workspace = new Workspace(session.project.root);
      const paths = [...input.writes.map((write) => write.path), ...input.deletes];
      const seen = new Set<string>();
      for (const file of paths) {
        const bad = serverChangePathProblem(file);
        if (bad) throw new StudioError(400, `${file}: ${bad}`);
        const key = file.normalize('NFC').toLowerCase();
        if (seen.has(key)) throw new StudioError(400, `${file}: 같은 경로가 두 번 있습니다`);
        seen.add(key);
        // 작업 폴더에서 기준을 읽는 파일은 시드하지 않는다(거부 목록: 모르면 걸린 것으로, 대소문자·정규화는 넓게 본다). 수리 실행의 게이트가
        // 선언(studio.yaml)·보호 경로(쓰기 직전 고정)·평가 자산(게이트를 만들 때의 지문)의 기준을 작업 폴더에서 잡으므로, 먼저 쓰면 그 값이 "원래 그랬던 것"이 된다
        const blocked = seedBaselineFile(session, file);
        if (blocked) throw new StudioError(400, `${file}: ${blocked}`);
        const scope = await terminalScopeDeny(session, 'Write', { file_path: file });
        if (scope) throw new StudioError(400, scope);
        try {
          await workspace.assertToolPath(file);
        } catch (error) {
          throw new StudioError(400, `${file}: ${describe(error)}`);
        }
      }
      for (const file of input.deletes) {
        const info = await lstat(path.join(workspace.root, file)).catch(() => undefined);
        if (!info?.isFile()) throw new StudioError(400, `${file}: 일반 파일만 지울 수 있습니다`);
      }
      for (const write of input.writes) await workspace.write(write.path, write.content);
      for (const file of input.deletes) await workspace.remove(file);
    } finally {
      setTerminalTaskContext(id, undefined);
    }
  } finally {
    session.serverApplying = undefined;
  }
}

/**
 * 서버가 쓸 파일을 하나도 쓰기 전에 전부 거르고, 모두 통과하면 쓴다. 거른 사유가 있으면 그 글을(아무것도 쓰지 않았다), 없으면 undefined.
 * 쓰는 도중 던지면 이미 쓴 것은 실행을 실패로 닫는 쪽(`abandonTerminalRun`)이 되돌린다.
 *
 * 변경 전 기준(`terminalVerification`: 샌드박스·계약 기준·요구사항 문서)은 **쓰기 전에** 잡는다. CLI의 쓰기 직전 훅이 하는 것과 같은 순서다 —
 * 쓴 뒤에 잡으면 쓴 내용이 기준이 되어 계약을 깨는 변경이 "원래 그랬던 것"이 된다
 */
async function writeServerChanges(
  session: Session,
  run: ActiveRun & { terminal: TerminalRunState },
  input: { writes: ReadonlyArray<{ path: string; content: string }>; deletes: readonly string[] },
): Promise<string | undefined> {
  // 쓰기 직전에 한 번 더: 그 사이 터미널이 열렸으면(열리지 않게 막았지만) 쓰지 않는다
  if (session.terminalOpened === true || hasWatch(session.snapshot.id)) return '터미널이 열린 세션이라 서버가 쓰지 않습니다';
  const card = session.terminalTaskContext;
  // 범위가 걸려 있지 않으면 범위 검사가 아무것도 막지 않는다(`terminalScopeDeny`는 맥락이 없으면 통과다). 허용 목록이므로 모르면 막는다
  if (!card) return '쓰기 범위가 걸려 있지 않아 서버가 쓸 수 없습니다';
  const paths = [...input.writes.map((write) => write.path), ...input.deletes];
  const seen = new Set<string>();
  for (const file of paths) {
    const bad = serverChangePathProblem(file);
    if (bad) return `${file}: ${bad}`;
    // 같은 파일을 쓰고 지우는 것은 순서에 따라 결과가 달라진다. 모르면 막는다
    // 대소문자를 구분하지 않는 볼륨(macOS·Windows 기본)과 유니코드 정규화에서 같은 파일이면 같은 경로로 본다
    const key = file.normalize('NFC').toLowerCase();
    if (seen.has(key)) return `${file}: 같은 경로가 두 번 있습니다`;
    seen.add(key);
  }
  let verification: TerminalVerification;
  try {
    verification = await untilAborted(AbortSignal.any([session.stop.signal, run.cancel.signal]), terminalVerification(session, run));
  } catch (error) {
    return `샌드박스를 준비하지 못해 서버가 쓸 수 없습니다: ${describe(error)}`;
  }
  for (const file of paths) {
    // CLI의 쓰기 도구 훅과 같은 판단이다: 쓰기 범위(허용 목록)와, 작업 복사본 밖을 가리키는 링크
    const scope = await terminalScopeDeny(session, 'Write', { file_path: file });
    if (scope) return scope;
    // 숨긴 이름(.git·.env·생성물)과 링크를 지나는 경로를 파일 도구와 같은 규칙으로 거른다(작업 공간이 쓰기·지우기에서 한 번 더 본다)
    try {
      await verification.workspace.assertToolPath(file);
    } catch (error) {
      return `${file}: ${describe(error)}`;
    }
  }
  // 지우기는 일반 파일만이다(작업 공간이 링크·폴더를 지우지 않는다)
  for (const file of input.deletes) {
    const info = await lstat(path.join(verification.workspace.root, file)).catch(() => undefined);
    if (!info?.isFile()) return `${file}: 일반 파일만 지울 수 있습니다`;
  }
  for (const write of input.writes) await verification.workspace.write(write.path, write.content);
  for (const file of input.deletes) await verification.workspace.remove(file);
  return undefined;
}

/**
 * 검증 게이트가 지문을 견주는 동안(이슈 #765) 터미널 에이전트 컨테이너를 멈춘다. 게이트는 검사 시작과 끝에 작업 복사본의
 * 지문을 견주는데, 그동안 컨테이너 안의 백그라운드 프로세스가 파일을 바꿨다가 끝나기 전에 되돌리면 잡지 못한다.
 * CLI는 Stop 훅의 응답을 기다리며 멈춰 있고 그 훅도 같은 컨테이너 안에서 도므로, 이 구간에 멈춰도 잃는 것이 없다.
 *
 * 멈추지 못하면 게이트를 돌리지 않고 onPauseFailed로 돌려보낸다. 풀지 못하면 알림만 남긴다 —
 * 다음에 이 세션의 컨테이너를 쓸 때 ensureAgentContainer가 멈춘 것을 먼저 푼다.
 *
 * 한계: 이 컴퓨터 방식(host)에는 멈출 컨테이너가 없어 pause가 undefined다. 그 방식에서는 컨테이너 밖의 셸이
 * 검사 중에 파일을 바꿨다가 되돌리면 지금처럼 잡지 못한다(게이트의 지문 견줌에만 기댄다).
 */
async function duringAgentContainerPause<T>(session: Session, pause: TerminalPause | undefined, work: () => Promise<T>, onPauseFailed: (reason: string) => T): Promise<T> {
  if (!pause) return work();
  try {
    await pause.pause(session.sandbox.id);
  } catch (error) {
    return onPauseFailed(describe(error));
  }
  try {
    return await work();
  } finally {
    await pause.unpause(session.sandbox.id).catch((error: unknown) => {
      emit(session, { type: 'notice', text: `검증 뒤 에이전트 컨테이너를 다시 움직이지 못했습니다: ${describe(error)}`, at: new Date().toISOString() });
    });
  }
}

/**
 * 턴 끝 판정에 넘길 사실 가운데 부를 때마다 그 순간 값으로 읽는 것들(ADR-212). 닫힘·미룬 위반·위반은 기다림(Git 맞추기·지문·변경 목록 읽기) 사이에 바뀔 수 있어
 * 판정을 다시 부를 때마다 다시 읽는다. `reads`는 그 칸에 닿았을 때 읽어 채운 사실이다
 */
interface TurnEndReads {
  git: GitCheck;
  /** Git 맞추기가 실행을 닫았을 때 그 글(훅 답으로 돌려준다) */
  gitSummary: string;
  fingerprint: FingerprintCheck;
  unchanged: UnchangedCheck;
  card: CardCheck;
  /** 카드 쓰기 범위 밖으로 바뀐 파일(정렬) */
  outside: string[];
  /** 명세 파일의 작업이 아직 채우지 못한 것(계약 파일, 나와야 하는 파일) */
  unmet: string[];
}

function turnEndFacts(session: Session, run: ActiveRun & { terminal: TerminalRunState }, reads: TurnEndReads): TurnEndFacts {
  const state = run.terminal;
  // Git 맞추기가 실행을 실패로 닫았으면 그 닫힘은 우리 것이다: 닫힘·위반을 다시 보지 않고 그 결과(`git_failed`)를 돌려준다
  const ownClose = reads.git === 'failed';
  return {
    closed: !ownClose && terminalRunClosed(session.life, run.ticket),
    pendingViolation: !ownClose && session.pendingViolation !== undefined,
    violation: !ownClose && state.violation !== undefined,
    readOnly: state.readOnly,
    readOnlyAfterWork: state.readOnlyAfterWork === true,
    git: reads.git,
    fingerprint: reads.fingerprint,
    verification: state.verification !== undefined,
    unchanged: reads.unchanged,
    doneTests: (session.terminalTaskContext?.doneTests ?? []).length > 0,
    hasCard: session.terminalTaskContext !== undefined,
    card: reads.card,
    unsettledAttempts: state.unsettledAttempts,
    gateAttempts: state.gate?.attempts ?? 0,
    maxAttempts: maxVerifyAttempts(session),
  };
}

/**
 * 턴의 끝(Stop 훅)의 판정을 따라 일한다. 판정은 코어가 한다(ADR-212, `session-terminal-turn-end.ts`): 사실을 읽어 넘기고, 돌려받은 할 일 하나를 한다.
 * 읽기가 부수 효과인 사실(Git 맞추기·지문·바뀐 파일 목록·카드 범위)은 판정이 그 칸에 닿았을 때 읽는다. 읽은 뒤에는 모든 사실을 다시 읽어 같은 판정을 다시 부른다.
 *
 * 판정을 부르는 자리는 모두 막는 쪽이다(여는 것은 통과 한 칸뿐이고 그 칸은 게이트를 지난 뒤에만 선다): 모르는 결정은 `unknown`으로 실패로 닫는다.
 */
async function finishTerminalTurn(session: Session, run: ActiveRun & { terminal: TerminalRunState }, text: string, arrivedMs: number): Promise<{ feedback?: string; message?: string }> {
  const state = run.terminal;
  const reads: TurnEndReads = { git: 'unread', gitSummary: '', fingerprint: 'unread', unchanged: 'unread', card: 'unread', outside: [], unmet: [] };
  // 사유 글이 이미 `[b-studio]`로 시작하면 다시 붙이지 않는다(이슈 #1303). `hookMessage`가 개행을 접고 앞머리를 한 번만 붙인다
  const closeMessage = (summary: string): { message: string } => ({ message: hookMessage(summary) });
  /** 감시가 담아 둔 위반을 그때는 열린 실행이 없었다면, 그 뒤 처음 끝나는 이 실행이 가져가 실패로 닫고 되돌린다 */
  const failForPendingViolation = (): Promise<{ message: string }> => {
    const reason = session.pendingViolation ?? '감지된 위반';
    session.pendingViolation = undefined;
    return failTerminalRunForViolation(session, run, reason);
  };

  // 명세 파일의 작업: 에이전트가 끝났다고 했다. 확인된 것과 다른 상태로 적게 알린다
  if (!terminalRunClosed(session.life, run.ticket)) session.terminalTaskContext?.plan?.onClaimed?.();

  // 감시를 믿을 수 있는지 먼저 묻는다(N17, ADR-219). 마지막 검사가 실패했거나 아직 한 번도 돌지 않았거나 pid를 모르면 감시는 그 자리에서 한 번 더 검사하고,
  // 그래도 믿을 수 없으면 통과로 닫지 않는다. 막는 쪽으로 정했다: 에이전트가 고칠 수 없는 감시의 문제라 피드백(재시도)은 같은 자리를 돌게 한다
  const watchProblem = await verifyWatch(session.snapshot.id);
  if (watchProblem !== undefined && state.violation === undefined) state.violation = watchProblem;

  // 1단계: 실행을 닫을 수 있는 읽기와 읽기만 칸. 옛 코드에서 `checking`을 세우기 앞이다(여기서 던지면 훅 오류로 돌아간다)
  for (;;) {
    const step = decideTurnEnd(turnEndFacts(session, run, reads));
    switch (step.kind) {
      case 'nothing':
        return {};
      case 'fail_pending_violation':
        return failForPendingViolation();
      case 'fail_violation':
        // 검증이 도는 중에 온 위반은 큐를 기다리지 않고 여기 적혀 있다. 통과로 남기지 않는다
        return failTerminalRunForViolation(session, run, state.violation ?? '감지된 위반');
      case 'need_git': {
        // 읽기만은 Git도 바꾸지 않는다. 훅을 우회해 요청 도중 커밋이 생겼으면 그 자리에서 되돌리고 실패로 닫는다(이슈 #699). 읽기만은 커밋할 수 없으므로 풀지 않는다(allowUnwind: false).
        // 만들기는 직접 만든 커밋을 풀어 검증에 넣고, 풀 수 없는 모양(브랜치 전환, 기록 되감기)이면 되돌리고 실행을 실패로 닫는다
        const reconciled = await reconcileTerminalGit(session, run, { allowUnwind: step.allowUnwind });
        reads.git = reconciled.failed ? 'failed' : 'aligned';
        reads.gitSummary = reconciled.summary;
        continue;
      }
      case 'git_failed':
        return closeMessage(reads.gitSummary);
      case 'need_fingerprint': {
        // 읽기만 실행은 파일을 바꾸지 않는다. 열릴 때 잡은 지문과 지금 지문을 견준다 — 사람이 요청 전에 미리 고쳐 둔 파일은 양쪽 지문에 모두 들어가 오탐하지 않는다.
        // 이 규칙은 훅과 무관하게 컨테이너 방식에도 똑같이 적용된다
        const before = state.readOnlyFingerprint;
        const after = await session.checkpoints.pendingFingerprint().catch(() => undefined);
        reads.fingerprint = before === undefined || after === undefined ? 'unknown' : before === after ? 'same' : 'different';
        continue;
      }
      case 'read_only_fail': {
        // 달라졌거나(훅이 우회되어 바뀐 채 끝났다) 재지 못했다(확신할 수 없다). 통과로 남기지 않고 실패로 닫고 되돌린다
        const changed = [...new Set([...(await session.checkpoints.pendingFiles()), ...(await session.checkpoints.pendingExcludedFiles())])];
        const reason = step.unverified ? '[jangseung] 읽기만 요청인데 파일이 바뀌었는지 확인하지 못했습니다' : `[jangseung] 읽기만 요청인데 파일이 바뀌었습니다: ${changed.slice(0, 5).join(', ')}`;
        const summary = await abandonTerminalRun(session, run, { status: 'failed', reason });
        return { message: hookMessage(summary) };
      }
      case 'read_only_done':
        // 이 실행이 바꾼 것이 없다(사람이 미리 고쳐 둔 파일이 있어도). 게이트를 돌리지 않고 답만 한 턴으로 끝낸다
        await settleTerminalRun(session, run, { status: 'done', summary: text || '바꾼 파일 없이 끝났습니다.' });
        return {};
      case 'unknown':
        return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 턴 끝의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
      default:
        break;
    }
    // 읽기만 칸을 지났다. 아래는 `checking`을 세우고 던지면 catch가 닫는 구간이다
    break;
  }

  const onEvent = (event: AgentEvent): void => {
    // 토큰은 러너만 낸다(세션 이벤트의 agent 꼴에도 없다). 게이트와 도구가 내는 것만 옮긴다
    if (event.type !== 'tokens') emit(session, { type: 'agent', runId: run.id, event });
  };
  if (text) onEvent({ type: 'text', text: clipText(text, TERMINAL_REQUEST_LIMIT) });
  // 샌드박스 켜기·게이트·완료 검사가 모두 이 상한 안에 끝나야 한다(ADR-217, N8). 넘으면 통과로 남기지 않고 실패로 닫는다
  const turnDeadline = startTurnDeadline(state, arrivedMs);
  const closeOnDeadline = async (): Promise<{ message: string }> => closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: deadlineReason(arrivedMs) }));
  state.checking = true;
  try {
    // 2단계: 바뀐 것 없음 → 카드 범위 → 게이트. 기준을 잡은 적이 없고 작업 복사본도 그대로면 답만 한 턴이다(샌드박스를 켜지 않고 끝낸다). 다만 카드에 완료 검사가
    // 있으면 이 지름길을 타지 않는다 — 게이트는 바뀐 파일이 없으면 test 단계를 돌리지 않아, 쓰기가 모두 거절돼 아무것도 안 바뀐 카드가 완료 명령이 있는데도 통과로 끝난다(#B6a 수정 2-1)
    const doneTests = session.terminalTaskContext?.doneTests ?? [];
    for (;;) {
      const step = decideTurnEnd(turnEndFacts(session, run, reads));
      if (step.kind === 'run_gate') break;
      switch (step.kind) {
        case 'nothing':
          return {};
        case 'fail_pending_violation':
          return failForPendingViolation();
        case 'fail_violation':
          return failTerminalRunForViolation(session, run, state.violation ?? '감지된 위반');
        case 'need_unchanged':
          // 명세 파일의 작업은 바뀐 것이 없어도 지름길로 끝내지 않는다: 계약 파일과 나와야 하는 파일을 본 뒤에만 끝난다
          if (session.terminalTaskContext?.plan !== undefined) {
            reads.unchanged = 'no';
            continue;
          }
          reads.unchanged = (await session.checkpoints.pendingFiles()).length === 0 && (await session.checkpoints.pendingExcludedFiles()).length === 0 ? 'yes' : 'no';
          continue;
        case 'settle_unchanged':
          await settleTerminalRun(session, run, { status: 'done', summary: text || '바꾼 파일 없이 끝났습니다.' });
          return {};
        case 'run_done_tests': {
          // 완료 검사만 서비스에서 직접 돌린다(게이트는 바뀐 파일이 없으면 돌릴 수 없다). 서비스가 떠 있어야 하므로 게이트와 같은 방식으로 샌드박스를 켠다.
          // 재시도 셈은 게이트 실패와 같은 unsettledAttempts를 쓴다
          const signal = AbortSignal.any([session.stop.signal, run.cancel.signal, state.deadline.signal]);
          signal.throwIfAborted();
          const ranDone = await turnDeadline.within(
            (async () => {
              await ensureBooted(session);
              const infra = await ensureReadySessionInfra(session, signal);
              if (!infra.ok) throw new Error(infra.reason);
              return runDoneTests(session.sandbox, doneTests, signal);
            })(),
          );
          if (!ranDone.ok) return closeOnDeadline();
          const failures = ranDone.value;
          // 완료 검사를 도는 동안 감시가 위반을 찾았으면(큐를 기다리지 않고 state.violation에 적힌다) 통과로 남기지 않는다. 위반이면 횟수를 세지 않는다
          if (failures.length > 0 && state.violation === undefined) state.unsettledAttempts += 1;
          const done = decideGateOutcome({
            path: 'done_tests',
            outcome: failures.length === 0 ? 'pass' : 'retry',
            cancelled: false,
            maxTurnsLimit: false,
            violation: state.violation !== undefined,
            unsettledAttempts: state.unsettledAttempts,
            gateAttempts: 0,
            maxAttempts: maxVerifyAttempts(session),
          });
          if (done.kind === 'pass') {
            await settleTerminalRun(session, run, { status: 'done', summary: text || '완료 조건을 통과했습니다.' });
            return {};
          }
          if (done.kind === 'fail_violation') return failTerminalRunForViolation(session, run, state.violation ?? '감지된 위반');
          if (done.kind === 'retry') return await retryOrClose(session, run, doneTestsFeedback(failures));
          return closeMessage(
            await abandonTerminalRun(session, run, {
              status: 'failed',
              reason: `완료 조건을 ${state.unsettledAttempts}번 통과하지 못했습니다: ${failures.map((failure) => failure.name).join(', ')}`,
            }),
          );
        }
        case 'need_card_scope': {
          // 카드의 쓰기 범위를 턴 끝에서도 본다(#B6a). 훅을 거치지 않은 변경(셸 명령 등)을 여기서 잡는다
          const card = session.terminalTaskContext;
          const changed = await changesOutsideTools(session);
          reads.outside = card ? changed.filter((file) => !isInScope(file, card.writableScope)).sort() : [];
          reads.unmet = card?.plan ? planTaskProblems(session.project.root, card.plan, changed) : [];
          reads.card = reads.outside.length > 0 || reads.unmet.length > 0 ? 'outside' : 'inside';
          continue;
        }
        case 'card_retry':
        case 'card_exhausted': {
          // 게이트를 돌리지 않고 돌려보내며, 게이트 실패와 같은 재시도 셈에 넣어 무한히 돌지 않게 한다
          const scope = session.terminalTaskContext?.writableScope ?? [];
          state.unsettledAttempts += 1;
          if (reads.unmet.length > 0) {
            const unmet = [...(reads.outside.length > 0 ? [`고쳐도 되는 경로(${scope.join(', ')}) 밖 파일을 바꿨습니다: ${reads.outside.slice(0, 20).join(', ')}. 되돌리세요.`] : []), ...reads.unmet];
            if (step.kind === 'card_exhausted') return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: `명세를 ${state.unsettledAttempts + (state.gate?.attempts ?? 0)}번 채우지 못했습니다: ${unmet.join(' ')}` }));
            return await retryOrClose(session, run, `[jangseung] 아직 끝나지 않았습니다.\n${unmet.map((line) => `- ${line}`).join('\n')}\n고친 뒤 턴을 끝내세요.`);
          }
          if (step.kind === 'card_exhausted') {
            return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: `이 카드의 쓰기 범위(${scope.join(', ')}) 밖 파일을 바꿨습니다: ${reads.outside.slice(0, 5).join(', ')}` }));
          }
          return await retryOrClose(
            session,
            run,
            `[jangseung] 이 카드의 쓰기 범위(${scope.join(', ')}) 밖 파일을 바꿨습니다: ${reads.outside.slice(0, 20).join(', ')}. 되돌린 뒤 턴을 끝내세요.`,
          );
        }
        default:
          // 1단계에서 끝났어야 하는 결정이거나 알아보지 못한 결정이다. 통과시키지 않고 닫는다
          return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 턴 끝의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
      }
    }
    const stage: GateStageFacts = { deadlineExceeded: false, pauseFailed: false, rejected: 'unread', gate: 'unread', moved: 'unread', doneTests: 'unread' };
    const prepared = await turnDeadline.within(terminalVerification(session, run));
    if (!prepared.ok) {
      // 샌드박스를 켜거나 변경 전 기준을 잡다가 상한을 넘겼다. 판정은 코어가 한다(시간 상한은 어느 칸보다 먼저 본다)
      stage.deadlineExceeded = true;
      if (decideGateStage(stage).kind === 'deadline') return closeOnDeadline();
      return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 검증 결과의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
    }
    const verification = prepared.value;
    const { tracker, gate } = verification;
    state.gate = gate;
    const started = performance.now();
    /** 게이트 밖 사유로 통과시키지 않았다. 센 뒤 돌려준다: 상한에 닿았는지는 게이트 쪽 횟수와 합쳐 판정이 정한다. 상한에 닿았을 때 쓸 글은 이 결과에 붙여 둔다 */
    const unsettledSummaries = new WeakMap<object, string>();
    const unsettled = (summary: string, feedback: string): GateOutcome => {
      state.unsettledAttempts += 1;
      const outcome: GateOutcome = { kind: 'retry', feedback };
      unsettledSummaries.set(outcome, summary);
      return outcome;
    };
    const moved = (files: readonly string[]): GateOutcome =>
      unsettled(
        `검증하는 동안 파일이 계속 바뀌어 통과시키지 않았습니다: ${files.slice(0, 5).join(', ')}`,
        ['[jangseung 검증 게이트] 검증하는 동안 바뀐 파일이 있어 통과로 인정하지 않았습니다.', ...files.slice(0, 20).map((file) => `- ${file}`), '뒤에서 파일을 바꾸는 명령이 돌고 있으면 끝낸 뒤 턴을 끝내세요.'].join('\n'),
      );
    // 게이트 단계에서 읽은 값. 판정(코어)이 돌려준 칸에 닿았을 때 읽어 `stage`에 채운다
    let checked: GateOutcome | undefined;
    let rejectedPaths: string[] = [];
    let movedPaths: string[] = [];
    let pauseReason = '';
    let doneFailures: Awaited<ReturnType<typeof runDoneTests>> = [];
    /** 판정이 읽으라는 칸을 읽는다. 읽다가 상한을 넘기면 그 사실을 세운다(상한 뒤에 끝난 결과는 쓰지 않는다) */
    const drive = async (stopAtDoneTests: boolean): Promise<GateStageStep> => {
      for (;;) {
        const step = decideGateStage(stage);
        switch (step.kind) {
          case 'need_rejected': {
            // 게이트가 다룰 수 없는 경로(비밀 파일, 생성물, 링크)가 바뀌었는가. 건너뛰면 검증하지 않은 파일이 체크포인트에 들어간다
            const read = await turnDeadline.within(tracker.sync());
            if (!read.ok) stage.deadlineExceeded = true;
            else {
              rejectedPaths = read.value.rejected;
              stage.rejected = rejectedPaths.length > 0 ? 'found' : 'clear';
            }
            continue;
          }
          case 'need_gate': {
            const read = await turnDeadline.within(gate.check());
            if (!read.ok) stage.deadlineExceeded = true;
            else {
              checked = read.value;
              // 알아보지 못한 결과 글은 코어가 닫는 쪽으로 읽는다
              stage.gate = read.value.kind as GateStageFacts['gate'];
            }
            continue;
          }
          case 'need_moved': {
            // 게이트는 수 초에서 수 분을 돈다. 그동안 파일이 바뀌었으면 게이트가 본 것과 지금이 다르다
            const read = await turnDeadline.within(tracker.sync());
            if (!read.ok) stage.deadlineExceeded = true;
            else {
              movedPaths = [...read.value.changed, ...read.value.rejected];
              stage.moved = movedPaths.length > 0 ? 'found' : 'clear';
            }
            continue;
          }
          case 'need_done_tests':
            if (stopAtDoneTests) return step;
            // 검증 상태가 이미 세워져 있어(도구 호출·쓰기 직전 훅) 이 게이트 경로로 왔더라도, 바뀐 파일이 없으면 게이트는 test 단계를
            // 돌리지 않는다(변경 0이면 곧바로 통과한다). 카드의 완료 검사가 있으면 여기서 대신 돌린다(#B6a 수정 3).
            // 바뀐 파일이 있으면 게이트의 test 단계가 workflow.tests(완료 검사 포함)를 이미 돌렸으므로 다시 돌리지 않는다
            if (doneTests.length > 0 && verification.workspace.changedFiles().length === 0) {
              const read = await turnDeadline.within(runDoneTests(session.sandbox, doneTests, AbortSignal.any([session.stop.signal, run.cancel.signal, state.deadline.signal])));
              if (!read.ok) stage.deadlineExceeded = true;
              else {
                doneFailures = read.value;
                stage.doneTests = doneFailures.length > 0 ? 'found' : 'clear';
              }
            } else stage.doneTests = 'clear';
            continue;
          default:
            return step;
        }
      }
    };
    // 첫 지문 동기화부터 게이트를 지나 마지막 지문 동기화까지를 컨테이너 일시정지로 감싼다(이슈 #765).
    // 이 컴퓨터 방식은 멈출 컨테이너가 없어 terminalPause가 undefined다 — 그 한계는 duringAgentContainerPause에 적었다
    const pause = sessionTerminalMode() === 'container' ? terminalPause() : undefined;
    let ended: GateStageStep = await duringAgentContainerPause(
      session,
      pause,
      () => drive(true),
      (reason) => {
        pauseReason = reason;
        stage.pauseFailed = true;
        return decideGateStage(stage);
      },
    );
    // 완료 검사는 컨테이너를 푼 뒤에 돈다(옛 순서 그대로). 읽은 뒤 같은 판정을 다시 부른다
    while (ended.kind === 'need_done_tests') ended = await drive(false);
    let outcome: GateOutcome;
    switch (ended.kind) {
      case 'deadline':
        return closeOnDeadline();
      case 'pass':
      case 'gate':
        // 통과는 모든 확인이 끝난 뒤의 한 칸뿐이다. 게이트가 돌려보냈거나 소진했거나 알아보지 못한 결과를 냈으면 그 결과 그대로다
        if (ended.kind === 'gate' && ended.result === 'unknown') {
          return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 검증 결과의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
        }
        outcome = checked!;
        break;
      case 'unsettled':
        switch (ended.reason) {
          case 'pause_failed':
            outcome = unsettled(
              `검증 동안 에이전트 컨테이너를 멈추지 못해 통과시키지 않았습니다: ${pauseReason}`,
              `[jangseung 검증 게이트] 검증 동안 에이전트 컨테이너를 멈추지 못해 통과로 인정하지 않았습니다(${pauseReason}). 턴을 다시 끝내 주세요.`,
            );
            break;
          case 'rejected':
            outcome = unsettled(`게이트가 검증할 수 없는 경로가 남아 통과시키지 않았습니다: ${rejectedPaths.slice(0, 5).join(', ')}`, rejectedChangeFeedback(rejectedPaths));
            break;
          case 'moved':
            outcome = moved(movedPaths);
            break;
          default:
            outcome = unsettled('완료 조건을 통과하지 못했습니다', doneTestsFeedback(doneFailures));
        }
        break;
      default:
        // 읽으라는 칸이 남았거나 알아보지 못한 결정이다. 통과시키지 않고 닫는다
        return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 검증 결과의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
    }
    // 게이트 뒤 판정: 취소 → 턴 상한 → 통과면 위반 → 재시도·소진. 사실은 이 줄에서 한꺼번에 읽고, 통과면 다음 줄에서 곧바로 실행을 떼어 그 사이에 기다림이 없다
    const gated = decideGateOutcome({
      path: 'gate',
      outcome: outcome.kind,
      cancelled: run.cancel.signal.aborted || session.stop.signal.aborted,
      maxTurnsLimit: state.limitReason === 'max_turns',
      violation: state.violation !== undefined,
      unsettledAttempts: state.unsettledAttempts,
      gateAttempts: gate.attempts,
      maxAttempts: maxVerifyAttempts(session),
    });
    switch (gated.kind) {
      case 'throw_cancel':
        throw run.cancel.signal.reason ?? session.stop.signal.reason;
      case 'fail_violation':
        // 게이트가 도는 동안 위반이 왔으면(큐를 기다리지 않고 state.violation에 적혔다) 통과시키지 않는다
        return failTerminalRunForViolation(session, run, state.violation ?? '감지된 위반');
      case 'retry':
        if (outcome.kind === 'retry') noteGateRepeat(session, run, outcome.feedback);
        return await retryOrClose(session, run, outcome.kind === 'retry' ? outcome.feedback : '[jangseung 검증 게이트] 검증을 통과하지 못했습니다.');
      case 'exhaust': {
        // 턴 상한에 닿은 실행은 재시도하지 않는다(#B5, ADR-131). 게이트를 통과하지 못하면 대화 실행처럼 실패로 닫고 되돌린다
        // 게이트가 이번 턴에 직접 상한으로 닫은 결과(outcome.kind === 'exhausted')일 때만 마지막 실패 검사와 이유를 덧붙인다. 앞 시도·게이트 밖 사유의 결과를 싣지 않는다
        const lastFailure = outcome.kind === 'exhausted' && gate.lastOutcome === 'exhausted' ? exhaustReasonSuffix(gate) : '';
        const summary = gated.maxTurns
          ? `최대 턴 수(${maxTurnsFor(session.project) ?? 0})를 넘었습니다`
          : gated.attempts
            ? (unsettledSummaries.get(outcome) ??
                attemptsExhaustedSummary(
                  gate.attempts,
                  state.unsettledAttempts,
                  clipText(outcome.kind === 'retry' ? outcome.feedback : '', 800),
                  maxVerifyAttempts(session),
                )) + lastFailure
            : outcome.kind === 'exhausted'
              ? outcome.summary + lastFailure
              : (unsettledSummaries.get(outcome) ?? '검증을 통과하지 못했습니다');
        const result = terminalResult(run, verification, 'failed', summary, 'exhausted', started);
        onEvent({ type: 'failed', result });
        return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: summary, platformFailure: gate.platformFailure }));
      }
      case 'pass':
        break;
      default:
        // 알아보지 못한 결과다. 열린 채 두지 않고 실패로 닫는다
        return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 검증 결과의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
    }
    // 통과: 여기부터는 취소를 받지 않는다(대화 창의 요청과 같다)
    state.gateRepeat = undefined;
    detachRun(session, run);
    session.terminalSaving = run;
    const head = session.snapshot.checkpoints[0]?.sha;
    // 커밋되는 내용이 방금 검증한 내용과 같아야 한다. git이 추적하지 않는 생성 파일은 인덱스에 없으므로 견줄 대상에서 뺀다
    const generated = new Set(await session.checkpoints.pendingExcludedFiles());
    const expectStaged = new Map([...tracker.tracked].filter(([file]) => !generated.has(file)));
    const expectExcluded = new Map([...tracker.tracked].filter(([file]) => generated.has(file)));
    const passed = terminalResult(run, verification, 'done', text, 'pass', started);
    // 턴 상한에 닿아 게이트만 통과한 실행은 하다 만 것으로 표시한다(#B5, ADR-131 덧붙임)
    if (state.limitReason === 'max_turns') passed.incomplete = 'max_turns';
    state.committedSha = undefined;
    try {
      if (gate.verified) onEvent({ type: 'stage', stage: 'checkpoint', source: 'platform' });
      await saveCheckpoint(session, run.id, state.request, checkpointBody(passed, false, { unguardedWrites: pause === undefined }), checkpointTrailers(passed), text, false, expectStaged, expectExcluded, (sha) => {
        state.committedSha = sha;
      });
    } catch (error) {
      // 저장이 던진 오류의 갈 곳은 코어가 정한다(ADR-217). 알아보지 못한 오류는 그대로 다시 던져 예외 경로가 분류한다
      const failure: SaveFailureKind = error instanceof HeadMovedError ? 'head_moved' : error instanceof StagedMismatchError ? 'staged_mismatch' : 'other';
      const next = decideSaveFailure(failure);
      if (next === 'rethrow') throw error;
      // 체크포인트는 만들어지지 않았다. 실행을 다시 열어 둔다(닫기를 시작했으면 열지 않는다)
      state.committedSha = undefined;
      session.terminalSaving = undefined;
      if (shouldReattach(session.run !== undefined, terminalRunClosed(session.life, run.ticket))) reattachRun(session, run);
      if (next === 'reconcile_then_rethrow') {
        // 게이트가 도는 사이 HEAD가 움직였다(뒤에서 끼워 넣은 커밋, 이슈 #706). 그 위에 체크포인트를 쌓지 않는다. 기억한 체크포인트로
        // 되돌리고(바뀐 파일은 보관본) 실행을 실패로 닫는다 — 턴 끝 Git 검사와 같은 처리다
        const reconciled = await reconcileTerminalGit(session, run, { allowUnwind: false });
        if (reconciled.failed) return closeMessage(reconciled.summary);
        throw error;
      }
      // 통과시킨 뒤 커밋하기 전에 내용이 바뀌었다. 체크포인트는 없고 작업 복사본은 그대로다
      outcome = moved((error as StagedMismatchError).files);
    }
    if (outcome.kind === 'pass') {
      const saved = session.snapshot.checkpoints[0];
      const checkpointed = saved !== undefined && saved.sha !== head;
      if (checkpointed) {
        if (passed.checks) session.lastGateChecks = passed.checks;
        collectGateTestReportsInBackground(session, evidenceBaseCheckpoint(session.snapshot.checkpoints)?.sha, passed.checks ?? [], verification.gateTests);
        syncRequirementIssuesInBackground(session);
        // 대화 창의 에이전트는 터미널에서 일어난 일을 모른다. 다음 요청에서 알린다
      }
      // 저장하는 동안 위반이 왔으면(`terminalViolation`이 이 실행의 위반으로 적었다) 통과로 닫지 않는다(S1). 체크포인트의 내용은 게이트가 본 내용과 같음을
      // 저장이 확인했으므로 체크포인트는 그대로 두고, 그 뒤 작업 복사본에 생긴 변경만 방금 남긴 체크포인트로 되돌린다. 이 판정과 닫기 시작 사이에 기다림이 없다
      if (decideAfterCheckpoint(state.violation !== undefined) === 'fail_violation') {
        const kept = checkpointed ? `검증을 통과한 내용은 체크포인트 ${saved.shortSha}로 남겼고, 저장하는 동안 감지된 일이라 그 체크포인트는 그대로 둡니다.` : undefined;
        return failTerminalRunForViolation(session, run, state.violation ?? '감지된 위반', kept);
      }
      onEvent({ type: 'done', result: passed });
      await settleTerminalRun(session, run, {
        status: 'done',
        summary: text || (checkpointed ? '검증을 통과해 체크포인트를 남겼습니다.' : '바꾼 파일 없이 끝났습니다.'),
        ...(passed.incomplete ? { incomplete: passed.incomplete } : {}),
        // 이 컴퓨터 방식은 검사 동안 멈출 컨테이너가 없었다(#850). 바꾼 파일이 없어 검사를 돌지 않은 실행에는 붙이지 않는다
        ...(pause === undefined && gate.verified ? { unguardedWrites: true as const } : {}),
      });
      return { message: checkpointed ? `[jangseung] 검증 통과 — 체크포인트 ${saved.shortSha}` : '[jangseung] 검증 통과 — 남길 변경이 없어 체크포인트는 만들지 않았습니다' };
    }
    // 통과시킨 뒤 내용이 바뀌어(StagedMismatch) 다시 돌려보낸다. 게이트 밖 사유 한 번을 세었으니 상한은 합쳐서 본다
    const again = decideGateOutcome({
      path: 'gate',
      outcome: outcome.kind,
      // 저장 중이라 취소를 받지 않았고, 턴 상한은 게이트 앞에서 이미 정했다(옛 코드와 같다)
      cancelled: false,
      maxTurnsLimit: false,
      violation: false,
      unsettledAttempts: state.unsettledAttempts,
      gateAttempts: gate.attempts,
      maxAttempts: maxVerifyAttempts(session),
    });
    if (again.kind === 'retry') return await retryOrClose(session, run, outcome.kind === 'retry' ? outcome.feedback : '[jangseung 검증 게이트] 검증을 통과하지 못했습니다.');
    if (again.kind === 'exhaust') {
      const summary =
        unsettledSummaries.get(outcome) ??
        attemptsExhaustedSummary(gate.attempts, state.unsettledAttempts, clipText(outcome.kind === 'retry' ? outcome.feedback : '', 800), maxVerifyAttempts(session));
      const result = terminalResult(run, verification, 'failed', summary, 'exhausted', started);
      onEvent({ type: 'failed', result });
      return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: summary, platformFailure: gate.platformFailure }));
    }
    return closeMessage(await abandonTerminalRun(session, run, { status: 'failed', reason: '[jangseung] 검증 결과의 판정을 알아보지 못해 통과시키지 않고 실패로 닫습니다' }));
  } catch (error) {
    // 예외 경로의 분류는 코어가 한다(ADR-217): 멈춤 → 남은 체크포인트 → 취소 → 시간 상한 → 플랫폼 실패 → 오류. 여기서는 사실을 읽고 돌려받은 칸을 한다.
    // 남은 체크포인트는 멈추지 않았을 때만 읽는다(멈춤이 먼저라 읽어도 쓰이지 않고, 읽기가 화면의 목록을 고친다)
    const stopped = session.stop.signal.aborted;
    const landed: { state: Landed; checkpoint?: Checkpoint } = stopped ? { state: 'no' } : await landedCheckpoint(session, run.id, state.committedSha);
    const boot = typeof error === 'object' && error !== null ? bootFailureErrors.get(error) : undefined;
    const close = decideTurnEndError({
      stopped,
      landed: landed.state,
      runCancelled: run.cancel.signal.aborted,
      deadlineExceeded: state.deadline.signal.aborted,
      // 플랫폼 실패는 이번 오류가 이번 실행에서 샌드박스를 켜지 못해 난 오류일 때만 인정한다. 세션에 남은 표시는 앞선 켜기의 것일 수 있다(트러블슈팅 254).
      // 코드가 원인일 수 있는 실패(서비스가 준비되지 않음 등)는 여기 넣지 않는다 — AI의 실패를 플랫폼 탓으로 가리지 않는다
      bootPlatformFailure: boot?.platform === true,
    });
    switch (close.kind) {
      case 'stopped':
        await settleTerminalRun(session, run, { status: 'cancelled', summary: '세션을 멈췄습니다.' });
        return {};
      case 'keep_landed': {
        // 체크포인트를 남긴 뒤(또는 남기는 도중 커밋이 끝난 뒤)에 던졌으면 그 체크포인트는 이미 검증을 지난 내용이다. 낡은 기준으로 되돌리지 않고
        // 알리고 실행만 닫는다(S14). 남았는지는 Git으로 본다 — 저장이 커밋한 뒤 던지면 화면의 체크포인트 목록이 아직 낡았다
        console.error('[b-studio] 체크포인트를 남긴 뒤 단계가 실패했습니다', error);
        const summary = `검증을 통과해 체크포인트 ${landed.checkpoint!.shortSha}를 남겼지만 그 뒤 단계에서 오류가 나 실행을 실패로 닫습니다. 체크포인트와 작업 복사본은 되돌리지 않았습니다: ${describe(error)}`;
        emit(session, { type: 'notice', text: `[jangseung] ${summary}`, at: new Date().toISOString() });
        await settleTerminalRun(session, run, { status: 'failed', summary });
        return closeMessage(summary);
      }
      case 'cancelled': {
        const summary = await abandonTerminalRun(session, run, { status: 'cancelled' });
        return { message: hookMessage(summary) };
      }
      case 'deadline':
        return closeOnDeadline();
      case 'platform': {
        // 샌드박스·도커 쪽 문제로 켜지 못해 검증하지 못했으면 b-studio 쪽 문제다(#943). 바꾼 코드의 탓으로 되돌리거나 AI의 성적에 넣지 않는다.
        // 체크포인트는 남기지 않으므로 다음 요청의 게이트가 이 변경을 다시 검증한다
        console.error('[b-studio] 터미널 실행의 검증 실패', error);
        const summary = await abandonTerminalRun(session, run, { status: 'error', reason: `검증을 끝내지 못했습니다: ${describe(error)}`, platformFailure: `샌드박스를 켜지 못했습니다: ${boot?.reason ?? describe(error)}` });
        return { message: hookMessage(summary) };
      }
      default: {
        console.error('[b-studio] 터미널 실행의 검증 실패', error);
        // 체크포인트가 남았는지 Git에서 읽지 못했으면 그 사실을 사유에 적는다(남았다고 보지 않고 지금까지처럼 닫는다)
        const unknownNote = close.landedUnknown ? ' (저장이 남긴 체크포인트가 있는지 Git에서 읽지 못해 확인하지 못했습니다)' : '';
        const summary = await abandonTerminalRun(session, run, { status: 'error', reason: `검증을 끝내지 못했습니다: ${describe(error)}${unknownNote}` });
        return { message: hookMessage(summary) };
      }
    }
  } finally {
    turnDeadline.clear();
    state.checking = false;
    if (session.terminalSaving === run) session.terminalSaving = undefined;
  }
}

/**
 * 돌려보낸 게이트 결과가 앞의 것과 같은 실패인지 세고, 문턱에 처음 닿으면 세션 알림을 낸다(#1568). **알리기만 한다** — 돌려보내는 글·시도 상한은 건드리지 않고,
 * 여기서 던져도 돌려보내기가 막히지 않도록 오류를 삼켜 로그로 남긴다(알림이 없는 쪽이 돌려보내기가 막히는 쪽보다 낫다)
 */
function noteGateRepeat(session: Session, run: ActiveRun & { terminal: TerminalRunState }, feedback: string): void {
  try {
    const step = stepGateRepeat(run.terminal.gateRepeat, feedback);
    run.terminal.gateRepeat = step.state;
    if (step.notify) emit(session, { type: 'notice', text: gateRepeatNotice(step.notify), at: new Date().toISOString() });
  } catch (error) {
    console.error('[b-studio] 같은 게이트 실패 알림을 내지 못했습니다', describe(error));
  }
}

/** 열린 터미널 실행의 "같은 게이트 실패가 이어지는 중" 표시(#1568). 알린 연속만 있고, 실행이 닫혔거나 열린 실행이 없으면 없다 */
export function sessionGateRepeat(id: string): GateRepeatView | undefined {
  const session = store.sessions.get(id);
  const run = session ? openTerminalRun(session) : undefined;
  return gateRepeatView(run?.terminal.gateRepeat);
}

/**
 * 게이트가 남긴 시험 보고를 뒤에서 모은다(ADR-217, N9). 모으지 못하면 이 체크포인트의 시험 근거가 비어 요구사항·올리기 전 점검이 "재확인 필요"로 보인다.
 * 요청 결과와 체크포인트는 그대로라 던지지 않고, 근거가 빠졌다는 알림만 남긴다(옛 코드는 아무 데도 남기지 않았다)
 */
function collectGateTestReportsInBackground(session: Session, verifiedSha: string | undefined, checks: readonly WorkflowCheck[], gateTests: readonly DeclaredGateTest[]): void {
  void collectGateTestReports(session, verifiedSha, checks, gateTests).catch((error: unknown) => {
    emit(session, { type: 'notice', text: `[jangseung] 게이트가 남긴 시험 보고를 모으지 못해 이 체크포인트의 시험 근거가 비어 있습니다. 요구사항과 올리기 전 점검에서 재확인이 필요하다고 보일 수 있습니다: ${describe(error)}`, at: new Date().toISOString() });
  });
}

/** 게이트 시간 상한을 시험에서만 바꾼다. 값이 없으면 Stop 훅 상한(`AGENT_HOOK_EVENTS.stop`)보다 여유만큼 앞이다 */
let gateDeadlineOverrideMs: number | undefined;
export function setTerminalGateDeadlineForTest(ms: number | undefined): void {
  gateDeadlineOverrideMs = ms;
}
function terminalGateDeadlineMs(): number {
  return gateDeadlineOverrideMs ?? gateDeadlineMs(AGENT_HOOK_EVENTS.stop);
}

/** 턴 끝 검증의 시간 상한이 지났을 때 실행을 닫는 사유 글 */
function deadlineReason(arrivedMs: number): string {
  return deadlineReasonOf(Math.round(terminalGateDeadlineMs() / 1000), AGENT_HOOK_EVENTS.stop, Math.round((Date.now() - arrivedMs) / 1000));
}

/**
 * 턴 끝 검증의 시간 상한(ADR-217, N8). `within`은 일이 상한 안에 끝나면 그 값을, 상한이 먼저 오면 `{ ok: false }`를 돌려주고 그 실행의 `deadline` 신호를 세운다(검사가 멈추도록).
 * 상한이 먼저 와도 일은 멈출 때까지 뒤에서 돌 수 있다: 뒤늦은 결과와 오류는 버린다(처리되지 않은 거절이 되지 않게 받아 둔다). 시각은 훅이 도착한 때부터 센다
 */
function startTurnDeadline(state: TerminalRunState, arrivedMs: number): { within: <T>(work: Promise<T>) => Promise<{ ok: true; value: T } | { ok: false }>; clear: () => void } {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const reached = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, Math.max(0, terminalGateDeadlineMs() - (Date.now() - arrivedMs)));
  });
  return {
    async within<T>(work: Promise<T>): Promise<{ ok: true; value: T } | { ok: false }> {
      work.catch(() => {});
      const result = await Promise.race([work.then((value) => ({ ok: true as const, value })), reached.then(() => ({ ok: false as const }))]);
      if (!result.ok && !state.deadline.signal.aborted) state.deadline.abort(new DOMException('검증 시간 상한을 넘었습니다', 'TimeoutError'));
      return result;
    },
    clear: () => clearTimeout(timer),
  };
}

/**
 * 통과한 턴 끝의 저장이 남긴 체크포인트를 알아본다(S14). `committedSha`는 그 저장이 실제로 만든 커밋이다(커밋하지 않았으면 없다).
 * 그 커밋이 지금 HEAD일 때만 남았다고 보고 화면의 체크포인트 목록을 Git에 맞춘다(저장이 커밋한 뒤 목록을 고치기 전에 던졌을 수 있다).
 * HEAD가 그 위로 더 움직였으면 없다. Git을 읽지 못했거나 목록을 맞추다 던졌으면 모르는 것(`unknown`)이다: 남았다고 보지 않고 지금까지처럼 닫되 사유에 확인하지 못했다고 적는다(ADR-217).
 * 받아들이는 조건은 코어가 정한다. 이 함수는 여는 쪽(되돌리기를 건너뛴다)이라 확인한 것만 받아들인다
 */
async function landedCheckpoint(session: Session, runId: string, committedSha: string | undefined): Promise<{ state: Landed; checkpoint?: Checkpoint }> {
  if (committedSha === undefined) return { state: 'no' };
  let latest: Checkpoint | undefined;
  let listed = true;
  try {
    [latest] = await session.checkpoints.list(2);
  } catch {
    listed = false;
  }
  const plan = landedPlan(committedSha, listed, latest?.sha);
  if (!plan.adopt || !latest) return { state: plan.state };
  try {
    if (session.snapshot.checkpoints[0]?.sha !== latest.sha) {
      session.snapshot.checkpoints = [latest, ...session.snapshot.checkpoints];
      await rememberGit(session, latest.sha);
      emit(session, { type: 'checkpoint', runId, checkpoint: latest });
      scheduleMergePreview(session);
      scheduleChangeSize(session, latest.sha);
    }
    return { state: 'yes', checkpoint: latest };
  } catch {
    return { state: 'unknown' };
  }
}

/**
 * 터미널 실행이 작업 복사본의 Git 기록을 b-studio가 기억한 것과 다르게 만들었는지 본다(이슈 #699). allowUnwind가 참이고
 * 같은 브랜치에서 기억한 체크포인트가 HEAD의 조상이면 에이전트가 직접 만든 커밋을 풀어(reset --soft) 검증에 넣는다.
 * 브랜치를 바꿨거나 분리된 HEAD이거나 기록을 되감았으면(풀 수 없는 모양) 지금 변경을 백업하고 기억한 체크포인트로
 * 되돌린 뒤 실행을 실패로 닫는다. 읽기만 실행은 풀지 않는다(allowUnwind: false) — 되돌리고 실패로만 닫는다.
 * 기억이 없으면(확인하지 못했으면) 통과로 두지 않고 실행을 실패로 닫는다.
 * 되돌려 실패로 닫았으면 { failed: true, summary }, 그 밖에는 { failed: false, summary: '' }
 */
async function reconcileTerminalGit(
  session: Session,
  run: ActiveRun & { terminal: TerminalRunState },
  { allowUnwind }: { allowUnwind: boolean },
): Promise<{ failed: boolean; summary: string }> {
  const remembered = session.git;
  // 기억이 없으면 확인하지 못한 것이다. 통과로 두지 않고 실패로 닫는다(이슈 #699)
  if (!remembered) {
    const summary = await abandonTerminalRun(session, run, {
      status: 'failed',
      reason: TERMINAL_TEXTS.gitMissingReason,
    });
    return { failed: true, summary };
  }
  // 같은 브랜치에서 위에 커밋만 얹었으면 풀어서 검증에 넣는다. 읽기만 실행(allowUnwind: false)은 풀지 않는다 — 읽기만은 커밋할 수
  // 없으므로 되돌리고 실패로 닫기만 한다
  const realigned = await realignGit(session, remembered, { allowUnwind });
  if (realigned.kind === 'same' || realigned.kind === 'unwound') return { failed: false, summary: '' };
  if (realigned.kind === 'unrestorable') {
    const reason = gitRealignFailureReason(realigned.which, describe(realigned.error));
    const summary = await abandonTerminalRun(session, run, { status: 'failed', reason });
    return { failed: true, summary };
  }
  const summary = await abandonTerminalRun(session, run, {
    status: 'failed',
    reason: gitRealignRestoredReason(realigned.which, realigned.files.length, realigned.backup?.id),
    // 사유가 이미 되돌림과 보관본을 말했다. 이 실행을 닫으며 또 되돌릴 것이 없으면 결과 글을 덧붙이지 않는다(이슈 #1303)
    outcomeKnown: true,
  });
  return { failed: true, summary };
}

/** 게이트의 결과를 실행 결과의 꼴로 옮긴다(체크포인트 본문과 트레일러, 대화 창의 결과 카드가 이 꼴을 읽는다) */
function terminalResult(run: ActiveRun, verification: TerminalVerification, status: 'done' | 'failed', summary: string, outcome: GateOutcome['kind'], startedMs: number): AgentResult {
  const { workspace, gate } = verification;
  return assembleTerminalResult({
    status,
    summary,
    changedFiles: workspace.changedFiles(),
    report: gate.report,
    checks: gate.checks,
    gateOutcome: outcome,
    passedStages: [...gate.passedStages],
    verifyAttempts: gate.attempts,
    // CLI가 텔레메트리로 알려 온 터미널 실행의 사용량(#726). 받은 것이 없으면 0이다
    usage: run.terminalUsage?.usage ?? { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0 },
    modelCalls: run.terminalUsage?.modelCalls ?? 0,
    usageByModel: run.terminalUsage?.usageByModel,
    gateMs: Math.round(performance.now() - startedMs),
  });
}

/** CLI가 끝났다(SessionEnd 훅). 열려 있던 실행을 닫는다 — 검증이 도는 중이면 그 검증이 닫는다 */
async function terminalCliEnded(id: string): Promise<void> {
  const session = terminalSession(id);
  // CLI가 끝났으면 사람을 기다릴 일도 없다(B7)
  clearTerminalAttention(session);
  if (session.terminalActivity) noteCliEnded(session.terminalActivity);
  const run = openTerminalRun(session);
  const feedback = run?.terminal.lastFeedback;
  // 판정은 수명 코어가 한다(ADR-210): 열린 실행이 없으면 할 일이 없고, 검사가 도는 중이면 미룬다는 표시를 실행에 남긴다(그 검사가 닫는다).
  // 아니면 피드백이 있었으면 실패로, 없으면 취소로 닫는다
  const action = cliEnded(session.life, terminalTicketOf(session), run?.terminal.checking ?? false, Boolean(feedback));
  if (!run || action === 'nothing' || action === 'defer') return;
  await run.terminal.serial(() =>
    feedback
      ? abandonTerminalRun(session, run, { status: 'failed', reason: cliEndedReasonOf(clipText(feedback, 4000)) })
      : abandonTerminalRun(session, run, { status: 'cancelled', reason: 'CLI가 끝나 요청을 닫았습니다.' }),
  );
}

/**
 * 사용 한도·인증·과부하 같은 API 오류로 턴이 끝났다(StopFailure 훅, #1284). CLI는 이때 Stop을 부르지 않아 실행이 열린 채 남고 다음 요청을 삼켰다.
 * CLI 종료(`terminalCliEnded`)와 같은 꼴로 닫되 늘 **실패로 닫고 되돌린다**(피드백이 없어도 취소가 아니다). 게이트는 돌리지 않는다 —
 * 오류로 끊긴 턴은 일을 마친 것이 아니어서, 돌려 통과시키면 덜 끝난 일이 `done`이 된다. 검사가 도는 중이면 미룬다(그 검사가 닫는다).
 * CLI는 사용 한도가 풀리면 같은 턴을 이어 갈 수 있다. 그때 오는 쓰기 도구 훅이 새 실행을 연다(닫은 실행에는 붙지 않는다).
 * `JANGSEUNG_TERMINAL_LIMIT_WAIT`를 켜면 Claude Code의 사용 한도만 닫기를 미루고 CLI가 이어 가기를 기다린다(ADR-385, session-limit-wait.ts).
 * 사람 기다림 표시(terminal_attention)는 만들지 않는다 — CLI는 입력 칸에서 쉬고 있고, 닫힌 실행의 실패 결과가 신호다
 */
async function terminalTurnFailed(id: string, input: HookInput): Promise<void> {
  const session = terminalSession(id);
  await refreshSessionSecretsIfSpecChanged(session);
  // 화면의 "지금 하는 일"을 지운다(정체 감시가 끝난 턴을 계속 지켜보지 않게). 마지막 답에는 오류 글이 남는다
  noteTurnEnded((session.terminalActivity ??= newTerminalActivity()), input, Date.now(), activityRedactor(session));
  const run = openTerminalRun(session);
  const feedback = run?.terminal.lastFeedback;
  const action = turnFailed(session.life, terminalTicketOf(session), run?.terminal.checking ?? false);
  if (!run || action !== 'failed') return;
  const close = (why: string) => run.terminal.serial(() => abandonTerminalRun(session, run, { status: 'failed', reason: `${why}${feedback ? `\n\n앞선 검증 결과:\n${clipText(feedback, 4000)}` : ''}` }));
  if (input.error === 'rate_limit' && run.terminal.limitWaitMs > 0 && terminalCliKind(session) === 'claude') {
    const held = startLimitWait(id, {
      runId: run.id,
      maxMs: run.terminal.limitWaitMs,
      signal: run.cancel.signal,
      cliAlive: () => sessionTerminalCliAlive(id),
      notify: (message) => emit(session, { type: 'agent', runId: run.id, event: { type: 'warning', message } }),
      // 기다린 시간을 정체로 세지 않는다
      resumed: () => noteTerminalActivity(session, run),
      close,
    });
    if (held) return;
  }
  await close(`API 오류(${apiErrorKind(typeof input.error === 'string' ? input.error : undefined)})로 턴이 끝나 요청을 닫았습니다.`);
}

/**
 * 검사가 재시도(피드백)로 끝났다. 에이전트에게 피드백을 돌려주고 실행을 연 채 둔다. 다만 검사가 도는 동안 CLI가 끝났다면(`terminalCliEnded`가 미뤘다)
 * 피드백을 받을 CLI가 없으므로 피드백 대신 실패로 닫고 되돌린다(ADR-210). 옛 코드는 실행이 열린 채 남아 점유가 풀리지 않았다
 */
async function retryOrClose(session: Session, run: ActiveRun & { terminal: TerminalRunState }, feedback: string): Promise<{ feedback?: string; message?: string }> {
  run.terminal.lastFeedback = feedback;
  if (retryRoute(session.life, run.ticket) === 'feedback') {
    session.terminalTaskContext?.plan?.onReturned?.(feedback);
    return { feedback };
  }
  const summary = await abandonTerminalRun(session, run, { status: 'failed', reason: cliEndedReasonOf(clipText(feedback, 4000)) });
  return { message: hookMessage(summary) };
}

/**
 * permission_prompt(권한 확인)·elicitation_dialog(되묻기)·agent_needs_input(입력 필요)는 언제나 사람을 기다리는 것으로 본다.
 * idle_prompt(입력 대기)는 열린 실행이 있을 때만 본다 — 실행이 끝난 뒤의 입력 대기는 사람이 볼 일이 아니다(B7)
 */
const TERMINAL_ATTENTION_ALWAYS = new Set(['permission_prompt', 'elicitation_dialog', 'agent_needs_input']);

/**
 * CLI가 사람을 기다린다(Notification 훅, B7): 권한 확인 창·되묻기·입력 대기에서 멈춰 있다.
 * 스냅샷에 표시만 남긴다 — 권한을 대신 허락하거나 CLI의 확인 창을 건너뛰지 않는다
 */
function terminalNotification(id: string, input: HookInput): void {
  const session = terminalSession(id);
  // codex는 Notification 대신 PermissionRequest 훅으로 권한 확인 창을 알린다(#825). 답은 주지 않는다
  const kind = input.hook_event_name === 'PermissionRequest' ? 'permission_prompt' : typeof input.notification_type === 'string' ? input.notification_type : '';
  if (!kind) return;
  if (kind === 'idle_prompt') {
    const open = openTerminalRun(session);
    if (!open) return;
    // 사람의 답을 기다리는 창이 떠 있는 동안의 입력 대기 알림은 입력창 신호가 아니다(그 창에 Enter가 가면 승인이 눌린다). 표시도 덮지 않는다
    if (open.terminal.humanPromptAt !== undefined) return;
    // 입력창에 있다는 긍정 신호는 이 알림뿐이다. 이 알림 뒤에 오는 다른 훅·텔레메트리는 모두 거둔다(noteTerminalBusy)
    open.terminal.cliAtInput = true;
    // 화면에 이미 권한·되묻기 표시가 걸려 있으면 입력 대기가 덮지 않는다
    const shown = session.snapshot.terminalAttention;
    if (shown && TERMINAL_ATTENTION_ALWAYS.has(shown.kind)) return;
  } else if (!TERMINAL_ATTENTION_ALWAYS.has(kind)) {
    // 모르는 종류는 건지 않는다(설정의 matcher가 거르지만 여기서도 본다)
    return;
  } else {
    // 사람의 답을 기다리는 창이 열렸다. 표시와 따로 기록한다(재촉이 이 창에 Enter를 보내지 않게). 이미 열려 있으면 처음 시각을 지킨다
    const open = openTerminalRun(session);
    if (open) open.terminal.humanPromptAt ??= Date.now();
  }
  // 무엇을 묻는지는 PermissionRequest가 안다(도구와 대상, #942). 같은 권한 창을 몇 초 뒤 알리는 Notification의 일반 문구로 덮지 않는다
  if (input.hook_event_name === 'PermissionRequest') {
    const at = setTerminalAttention(session, kind, permissionMessage(input));
    notePermission((session.terminalActivity ??= newTerminalActivity()), input, at, activityRedactor(session));
    return;
  }
  const current = session.snapshot.terminalAttention;
  if (kind === 'permission_prompt' && current?.kind === 'permission_prompt' && current.message) return;
  setTerminalAttention(session, kind, typeof input.message === 'string' ? notificationMessage(input.message) : '');
}

/**
 * 지켜보기만 하는 훅이 왔다(#920). 화면의 활동에 넣고, 메인 에이전트의 도구 훅이면 CLI가 움직인다는 뜻이므로
 * 정체 감시를 갱신하고 사람을 기다림 표시(B7)를 푼다(권한을 허락받아 도구가 끝났다). 서브에이전트의 훅은 메인의 대기를 풀지 않는다
 */
async function terminalActivityHook(id: string, input: HookInput): Promise<void> {
  const session = terminalSession(id);
  // 이 도구가 studio.yaml에 시크릿을 선언했으면 그 출력부터 가린다(#1879)
  await refreshSessionSecretsIfSpecChanged(session);
  noteActivityHook((session.terminalActivity ??= newTerminalActivity()), input, Date.now(), activityRedactor(session));
  const event = input.hook_event_name;
  if (typeof input.agent_id === 'string' && input.agent_id) return;
  if (event !== 'PostToolUse' && event !== 'PostToolUseFailure' && event !== 'PreToolUse') return;
  const run = openTerminalRun(session);
  if (run) noteTerminalActivity(session, run, { settled: true });
  else clearSettledTerminalAttention(session);
}

/**
 * 활동 기록(#1411)에 넣는 글의 가림: 이 세션의 샌드박스가 아는 비밀 값을 가린다(코드 탭 diff와 같은 수단, `sandbox.redact`).
 * 세션이 바뀌어도 부를 때마다 지금 샌드박스로 읽는다. 샌드박스가 가림을 못 하면 던지고, 활동 기록은 그 글을 남기지 않는다
 */
function activityRedactor(session: Session): (text: string) => string {
  return (text) => session.sandbox.redact(text);
}

/**
 * 세션 터미널의 에이전트별 최근 활동 기록(#1411, ADR-232). 기억에만 있다(세션 기록에 저장하지 않는다). 세션이 없으면 404,
 * 중지된 세션이거나 받은 것이 없으면 빈 목록이다. 쓸 수 없는 서버에서는 터미널 출력 통로와 같은 말로 거절한다(터미널 화면에 이미 보이는 내용이라 같은 서버 조건을 쓴다)
 */
export function sessionTerminalActivityLog(id: string, agent?: string): ActivityLogView {
  if (!sessionTerminalAllowed()) throw new StudioError(403, terminalClosedMessage());
  const session = store.sessions.get(id);
  if (!session) {
    if (archived.has(id)) return { agents: [] };
    throw new StudioError(404, '세션을 찾을 수 없습니다');
  }
  return activityLog(session.terminalActivity, agent === undefined ? {} : { agent }) ?? { agents: [] };
}

/** 화면에 싣는 터미널 CLI의 활동(#920). 기억에 없는 세션이거나 받은 것이 없으면 없다 */
export function sessionTerminalActivity(id: string): TerminalActivityView | undefined {
  return activityView(store.sessions.get(id)?.terminalActivity);
}

/** 세션의 관문이 부르는 처리들. 세션은 부를 때마다 id로 찾는다(이어서 작업하면 세션 객체가 바뀐다) */
function terminalGatewayHandlers(id: string): TerminalGatewayHandlers {
  return pulseAfterCalls(withLimitWait(id, {
    // 세션 시작 훅이 이 안내를 받아 간다. CLI가 떴다는 뜻이기도 하다 — 화면은 그때부터 다른 패널의 글을 터미널에 붙여 넣는다
    note: async () => {
      const note = terminalGatewayNote(terminalSession(id).project, sessionTerminalMode());
      // mod가 불러와졌다는 신호다(Command Code, 보안 검토). 기다리던 시계를 세운다. reload 뒤 새로 뜬 것도 같다
      noteModStarted(id);
      noteSessionTerminalCli(id, true);
      return note;
    },
    prompt: (input) => {
      noteTerminalBusy(id);
      closeHumanPrompt(id);
      // 요청을 보냈다는 것은 CLI가 떠 있다는 뜻이다. 세션 시작 훅을 놓친 경우(스튜디오가 다시 읽힌 뒤)에도 여기서 바로잡는다
      // 요청을 보냈으니 desk에 보이던 "쓰다 만 글"은 넘어갔다(promptSubmitted)
      noteSessionTerminalCli(id, true, { promptSubmitted: true });
      return terminalPromptSubmitted(id, input);
    },
    preTool: (input) => {
      noteTerminalBusy(id);
      return terminalToolStarting(id, input);
    },
    stop: (input) => {
      noteTerminalBusy(id);
      closeHumanPrompt(id);
      return terminalTurnEnded(id, input);
    },
    sessionEnd: async (input) => {
      noteTerminalBusy(id);
      // mod만 다시 불러오는 것(reload)은 CLI의 끝이 아니다. 새 mod의 session-start가 시간 안에 오는지 시계로 본다(설정이 reload 뒤 mod를 껐을 수 있다)
      if (input.reason === 'reload' && terminalCliKind(terminalSession(id)) === 'commandcode') {
        noteModReloading(id);
        return;
      }
      // OpenCode의 플러그인은 인스턴스가 다시 만들어질 때(설정 다시 읽기)와 CLI가 끝날 때 똑같이 끝을 알린다(ADR-241). 구별할 수 없으므로 열린 실행을 닫지 않는다:
      // 닫으면 다시 만들어진 것일 때 지금까지의 변경이 되돌려진다. CLI 표시만 내리고, 다시 뜬 플러그인의 session-start가 올리고, 열린 실행은 다음 요청이 이어 간다
      if (input.reason === 'dispose' && terminalCliKind(terminalSession(id)) === 'opencode') {
        noteSessionTerminalCli(id, false);
        return;
      }
      noteSessionTerminalCli(id, false);
      await terminalCliEnded(id);
    },
    stopFailure: (input) => {
      noteTerminalBusy(id);
      closeHumanPrompt(id);
      return terminalTurnFailed(id, input);
    },
    notification: async (input) => {
      noteTerminalBusy(id);
      terminalNotification(id, input);
    },
    activity: async (input) => {
      noteTerminalBusy(id);
      // 메인 에이전트의 도구 끝 훅만 창이 닫혔다는 사건이다(서브에이전트의 도구는 메인의 창을 닫지 않는다)
      if ((input.hook_event_name === 'PostToolUse' || input.hook_event_name === 'PostToolUseFailure') && !(typeof input.agent_id === 'string' && input.agent_id)) closeHumanPrompt(id, { settled: true });
      return terminalActivityHook(id, input);
    },
    statusline: async (input) => {
      noteStatusline((terminalSession(id).terminalActivity ??= newTerminalActivity()), input);
    },
    telemetry: async (body) => {
      noteTerminalBusy(id, { hook: false });
      await terminalTelemetry(id, body);
    },
    conversation: (conversation) => noteTerminalConversation(id, conversation),
    startupCheck: (input) => startupCheckAnswer(terminalSession(id).snapshot.workDir, input),
    toolSpecs: () => {
      const session = terminalSession(id);
      return [...gatewayToolSpecs(session.project), ...(session.terminalBoard?.specs ?? [])] as ReturnType<typeof gatewayToolSpecs>;
    },
    runTool: (name, args) => {
      noteTerminalBusy(id);
      return runTerminalTool(id, name, args);
    },
  }));
}

/** 테스트가 관문의 서버 없이 처리만 부르는 자리 */
export function terminalGatewayHandlersForTest(id: string): TerminalGatewayHandlers {
  return terminalGatewayHandlers(id);
}

/** 테스트가 작업 복사본 밖에 기억한 Git 상태(이슈 #699)를 직접 보는 자리 */
export function rememberedGitForTest(id: string): RememberedGit | undefined {
  return store.sessions.get(id)?.git;
}

/** 테스트가 기억을 지우거나 바꿔 "확인하지 못한 상태"를 흉내 내는 자리(이슈 #699) */
export function setGitMemoryForTest(id: string, remembered: RememberedGit | undefined): void {
  const session = store.sessions.get(id);
  if (session) session.git = remembered;
}

function requireSession(id: string): Session {
  const session = store.sessions.get(id);
  if (session) return session;
  if (archived.has(id)) throw new StudioError(409, '중지된 세션입니다. 이어서 작업하면 새 샌드박스를 띄웁니다');
  throw new StudioError(404, '세션을 찾을 수 없습니다');
}

/**
 * 지금 서버 모드. 오타가 조용히 다른 모드(특히 비용이 드는 모드)로 떨어지지 않도록 모르는 값은 거부한다.
 * capabilities가 같은 값을 읽어 "지금 쓸 수 있는 방식"을 알린다 — 두 곳이 갈라지지 않게 한 곳에서 읽는다
 */
export function sessionMode(env: Record<string, string | undefined> = process.env): SessionMode {
  const value = readEnv(env, 'JANGSEUNG_MODE')?.trim();
  if (!value || value === 'api') return 'api';
  if (value === 'claude-code' || value === 'codex' || value === 'commandcode' || value === 'opencode' || value === 'gemini' || value === 'demo') return value;
  throw new StudioError(500, `JANGSEUNG_MODE는 api, claude-code, codex, commandcode, opencode, gemini, demo 중 하나여야 합니다 (지금 값: ${value})`);
}

/** 세션 백엔드로 고를 수 있는 값(demo 제외). 서버 모드는 기본값이고 JANGSEUNG_BACKENDS가 허용 목록을 넓힌다 */
export const SESSION_BACKENDS = ['api', 'claude-code', 'codex', 'commandcode', 'opencode', 'gemini'] as const;

/**
 * 이 서버에서 쓸 수 있는 백엔드. 서버 모드는 언제나 포함하고(계획 기본·통합 세션) JANGSEUNG_BACKENDS가 더한다.
 * 비우면 서버 모드 하나뿐이라 지금과 한 글자도 다르지 않다. demo면 고를 수 없다(데모는 섞지 않는다).
 */
/**
 * 저장된 세션을 이어서 돌려도 되는 백엔드인지 확인하고 그 백엔드를 돌려준다. 지금 서버가 허용하지 않으면 409.
 * 저장된 backend가 없는 옛 기록은 만들 때의 서버 모드(mode)로 본다
 */
export function assertResumableBackend(
  snapshot: Pick<SessionSnapshot, 'mode' | 'backend'>,
  serverMode: SessionMode = sessionMode(),
  env: Record<string, string | undefined> = process.env,
): SessionMode {
  const backend = sessionBackend(snapshot);
  if (!allowedBackends(serverMode, env).has(backend)) {
    throw new StudioError(
      409,
      `이 세션은 ${backend} 백엔드로 만들었는데, 지금 스튜디오는 이 백엔드를 허용하지 않습니다. JANGSEUNG_MODE=${backend}로 실행하거나 JANGSEUNG_BACKENDS에 ${backend}를 넣은 뒤 이어서 작업하세요`,
    );
  }
  return backend;
}

export function allowedBackends(serverMode: SessionMode = sessionMode(), env: Record<string, string | undefined> = process.env): Set<SessionMode> {
  if (serverMode === 'demo') return new Set<SessionMode>(['demo']);
  const allowed = new Set<SessionMode>([serverMode]);
  for (const raw of (readEnv(env, 'JANGSEUNG_BACKENDS') ?? '').split(',')) {
    const value = raw.trim();
    if (!value) continue;
    if (!(SESSION_BACKENDS as readonly string[]).includes(value)) {
      throw new StudioError(500, `JANGSEUNG_BACKENDS에 알 수 없는 백엔드가 있습니다: ${value} (api, claude-code, codex, commandcode, opencode, gemini)`);
    }
    allowed.add(value as SessionMode);
  }
  return allowed;
}

/**
 * 세션 백엔드를 확정한다. 요청이 없으면 서버 모드, 있으면 허용 목록에서만 받는다(HTTP 400).
 * demo 서버에서는 백엔드를 고를 수 없다(데모는 섞지 않는다).
 */
export function resolveSessionBackend(requested: string | undefined, env: Record<string, string | undefined> = process.env): SessionMode {
  const serverMode = sessionMode(env);
  const allowed = allowedBackends(serverMode, env);
  if (serverMode === 'demo') {
    // 라우트가 확정한 값('demo')을 createSession이 다시 확정하므로, 같은 값은 통과시켜야 한다(두 번 불러도 같은 결과).
    // 이 검사가 없던 때 데모 서버에서 세션을 하나도 만들 수 없었다(#128 화면 확인에서 발견)
    if (requested && requested !== 'demo') throw new StudioError(400, '데모 모드에서는 백엔드를 고를 수 없습니다');
    return 'demo';
  }
  if (!requested) return serverMode;
  if (!allowed.has(requested as SessionMode)) {
    throw new StudioError(400, `이 서버에서 쓸 수 없는 백엔드입니다: ${requested} (쓸 수 있는 백엔드: ${[...allowed].join(', ')})`);
  }
  return requested as SessionMode;
}

/** 이 세션이 실제로 쓰는 백엔드. 이 필드가 생기기 전 기록은 mode를 쓴다(그때 mode가 곧 서버 모드였다) */
export function sessionBackend(snapshot: Pick<SessionSnapshot, 'mode' | 'backend'>): SessionMode {
  return snapshot.backend ?? snapshot.mode;
}

/**
 * CLI 러너에 넘길 모델. 레인 세션은 고른 모델을 snapshot.modelId에 담는다(예: `sonnet`).
 * 계획의 기록용 id(`local-cli:...`)는 실제 모델 이름이 아니므로 넘기지 않고 환경 변수로 떨어진다.
 */
export function cliModelOverride(modelId: string | undefined): string | undefined {
  const value = modelId?.trim();
  return value && !value.startsWith('local-cli') ? value : undefined;
}

export interface BackendPreflights {
  /** projectRoot는 실행 파일을 고르지 않는 폴더일 뿐 띄우는 폴더가 아니다: 로그인 확인은 빈 임시 폴더에서 돈다(#1845) */
  claudeCode?: (input: { projectRoot: string; env?: NodeJS.ProcessEnv }) => Promise<{ ok: true } | { ok: false; reason: string }>;
  codex?: (input?: { env?: NodeJS.ProcessEnv }) => Promise<{ ok: true } | { ok: false; reason: string }>;
  commandCode?: () => Promise<{ ok: true } | { ok: false; reason: string }>;
  openCode?: () => Promise<{ ok: true } | { ok: false; reason: string }>;
  gemini?: () => Promise<{ ok: true } | { ok: false; reason: string }>;
}

/**
 * CLI 백엔드는 세션을 만들기 전에 로그인을 확인한다. 실패하면 샌드박스를 띄우지 않고 이유를 돌려준다.
 * 확인 함수를 주입할 수 있게 빼 두어(테스트) 실제 CLI를 부르지 않고 검사할 수 있다.
 */
export async function assertBackendReady(backend: SessionMode, projectRoot: string, preflights: BackendPreflights = {}, env?: NodeJS.ProcessEnv): Promise<void> {
  // env는 고른 AI 계정의 환경(#885). claude-code·codex만 계정마다 설정 폴더를 둔다
  if (backend === 'claude-code') {
    // 프로젝트 루트는 실행 파일을 고르지 않는 폴더로만 넘긴다. 저장소의 .claude/settings.json이 로그인 판단을 바꾸지 못하게 빈 임시 폴더에서 띄운다(#1845)
    const result = await (preflights.claudeCode ?? preflightClaudeCode)({ projectRoot, ...(env ? { env } : {}) });
    if (!result.ok) throw new StudioError(409, `로컬 Claude Code를 쓸 수 없습니다: ${result.reason}`);
    return;
  }
  if (backend === 'codex') {
    const result = await (preflights.codex ?? preflightCodex)(env ? { env } : undefined);
    if (!result.ok) throw new StudioError(409, `로컬 Codex를 쓸 수 없습니다: ${result.reason}`);
    return;
  }
  if (backend === 'commandcode') {
    const result = await (preflights.commandCode ?? preflightCommandCode)();
    if (!result.ok) throw new StudioError(409, `로컬 Command Code를 쓸 수 없습니다: ${result.reason}`);
    return;
  }
  if (backend === 'opencode') {
    const result = await (preflights.openCode ?? preflightOpenCode)();
    if (!result.ok) throw new StudioError(409, `로컬 OpenCode를 쓸 수 없습니다: ${result.reason}`);
    return;
  }
  if (backend === 'gemini') {
    const result = await (preflights.gemini ?? preflightGemini)();
    if (!result.ok) throw new StudioError(409, `로컬 Gemini를 쓸 수 없습니다: ${result.reason}`);
  }
}

/** 운영자가 정한 세션 토큰 한도. 잘못 적은 값이 "한도 없음"으로 넘어가지 않도록 샌드박스를 만들기 전에 거부한다 */
function sessionTokenLimit(): number | undefined {
  try {
    return parseTokenLimit(readEnv(process.env, 'JANGSEUNG_SESSION_TOKEN_LIMIT'));
  } catch (error) {
    throw new StudioError(500, describe(error));
  }
}

/**
 * 스튜디오 서버가 종료 신호를 받으면 샌드박스 정리 명령을 따로 띄워 두고 마지막 상태를 남긴다.
 * next dev는 신호를 넘긴 자식 프로세스를 100ms 뒤 강제 종료하므로(NEXT_EXIT_TIMEOUT_MS) 정리를 기다릴 수 없다.
 * 상태를 중지로 바꾸지 않으므로, 따로 띄운 정리가 실패해도 다음 실행의 복구가 다시 정리한다
 */
function registerCleanup(): void {
  if (store.cleanupRegistered) return;
  store.cleanupRegistered = true;

  let cleaning = false;
  const cleanup = (signal: NodeJS.Signals) => {
    // 터미널의 Ctrl+C와 next dev가 넘긴 신호가 함께 온다
    if (cleaning) return;
    cleaning = true;
    void closeAllServicePreviewProxies();
    for (const session of store.sessions.values()) {
      if (session.snapshot.status === 'stopped') continue;
      session.stop.abort();
      session.persist.cancel();
      try {
        // 샌드박스를 내리는 명령과, 그 밖에 있는 세션 터미널의 컨테이너를 지우는 명령. 터미널의 컨테이너는 실험 기능을 켰을 때만 있다
        const commands = [providerFromEnv().cleanupCommand?.(session.sandbox.id), sessionTerminalAllowed() ? agentCleanupCommand(session.sandbox.id) : undefined];
        for (const command of commands) {
          if (!command) continue;
          // 새 프로세스 그룹으로 띄워 터미널의 신호와 스튜디오의 강제 종료가 닿지 않게 한다
          const child = spawn(command.command, command.args, { cwd: tmpdir(), detached: true, stdio: 'ignore' });
          child.on('error', (error) => console.error('[b-studio] 샌드박스 정리 명령을 실행하지 못했습니다', error));
          child.unref();
        }
        session.persist.flushSync(persistState(session));
      } catch (error) {
        console.error('[b-studio] 종료할 때 세션을 정리하지 못했습니다', session.snapshot.id, error);
      }
    }
    // Next의 신호 처리를 끈 실행(NEXT_MANUAL_SIG_HANDLE)에서는 직접 끝낸다
    if (process.env.NEXT_MANUAL_SIG_HANDLE) process.exit(signal === 'SIGINT' ? 130 : 143);
  };
  process.on('SIGINT', () => cleanup('SIGINT'));
  process.on('SIGTERM', () => cleanup('SIGTERM'));
}
