/**
 * `jangseung desk`: herdr처럼 터미널 하나에서 여러 AI CLI를 나란히 쓰는 작업대(#837, ADR-183).
 *
 * 화면·키·스튜디오 손님은 따로 테스트한 순수 함수와 작은 객체이고, 여기서는 그것들을 잇는다:
 * 키 → handleInput → 할 일(입력 보내기, 칸 열기, 새 요청 …) → 스튜디오 API, 터미널 출력 → 칸 해석 → 화면 그리기.
 * 터미널을 대체 화면 버퍼로 바꾸고 raw 모드로 두므로, 어떤 길로 끝나든 되돌린다
 */
import { execFile, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { StudioClient, StudioRequestError, findStudio, launchDir, splitChoice } from './client';
import { connectRemote } from './remote-desk';
import { colorDepth, deskConfigDir, loadDeskConfig, loadDeskLayout, loadFeatures, saveDeskConfig, saveDeskLayout, type DeskConfig, type DeskLayout, type DeskPrefix } from './config';
import { dockerReady } from './docker';
import { repositoryNote } from './repository-note';
import { createDraftStore, draftFits, MAX_DRAFT_BYTES, MAX_DRAFTS, type DeskDraftStore } from './drafts';
import { PrefixInputSource, systemInputSources, type InputSources } from './input-source';
import { BROWSING, SHELL_ID, SHELL_TAKEN, flushPending, handleInput, initialState, prunePins, isShellId, openFolderScreen, pasteFor, promptProjects, reselect, setSidePast, sideAgentOf, sideFoldOf, sidePastOf, toInnerKeys, tabCommand, type DeskState, type Effect, type SessionAction } from './keys';
import { insideFailed, insideLoaded, type InsideState } from './inside';
import { isPinId, pinFailed, pinLoaded, pinTitle, renderPin, scrollPin, type PinState } from './pinned';
import { changesFailed, changesLoaded, openChanges, type ChangesEffect, type ChangesState, type DeskComment } from './changes';
import { loadComments, saveComments } from './comments-store';
import { captureScreenText, cleanField, cleanNoteText, createNoteRedactor, createNoteStore, noteSession, screenKind, type DeskNoteStore, type NewDeskNote, type NoteRedact, type PaneCapture } from './notes';
import { cliVersion } from '../install-mode';
import { applyListing, listingFailed, type FolderEffect, type FolderState } from './folder';
import { PaneTerminal } from './pane';
import { asksPermission, peekFor } from './permission-peek';
import { ExecServer, deskExecDir, type ExecHost, type ShellInfo } from './exec-socket';
import { planShell } from './shell-integration';
import { ShellExec, type ExecRequest } from './shell-exec';
import type { ClaudeAsk } from './osc133';
import { LOST, ShellKeep, ShellLimitError, type KeptShell, type ShellScreen, type Size } from './shell-keep';
import { placeShells } from './shell-places';
import type { DeskPlan, LaneChoice, PlansEffect, PlansState } from './plans';
import { clipWords, needsYou, spaceItems, spaceScreen, spriteFor } from './cards';
import { projectHere, sameFolder, worthOpening } from './here';
import { helpMaxOffset, plusTabRect, previewLine, renderScreen, sidebarView, spaceRect, type PaneView } from './render';
import { recordsScrollLimit, statsLoad, type RecordsLoad } from './records';
import { fit, gridFor, leafCount, placePanes, PRESET_GRIDS, tabBarShown, terminalSize, type GridPath, type PaneLayout } from './screen';
import { AT_LIMIT, gatherShells, moveDivider, splitSpots, TOO_MANY_SHELLS } from './splits';
import { CLOSE_TAB, paneScreen, TAB_NAME_WIDTH, tabBarLayout } from './tab-bar';
import { adoptOrphanTabs, allPanes, allSlots, closeTab, currentPanes, currentTab, dropTab, emptyPanes, newTabId, openSession, placeQuietly, removeSessions, replacePane, showTab, SLOT_COUNT, spaceTabs, type SavedTab, type TabsSnapshot } from './tabs';
import { createTabsStore, mirrorOf, type DeskTabsStore } from './tabs-store';
import { parsePatch, type DetailAction, type DetailState, type EvidenceLoad } from './session-detail';
import { agentStatus, backendLabel, byUrgency, deskSessions, deskSpaces, endedLongAgo, gateStatus, keepOrder, sideTargets, urgencyRank } from './sidebar';
import { graphicsMode, KittyImages, type GraphicsMode } from './kitty';
import { defaultSprite, loadSprite, MIN_FRAME_MS, pickSprite, readSprite, scanSprites, shortestFrame, spriteDir, type Sprite } from './sprite';
import { applyRuntimeEvent, type RuntimeEffect } from './runtime';
import { fleetOptions, placeMembers, type FleetsEffect, type FleetsState } from './fleets';
import { loaded, openRequirements, REQUIREMENTS_FILE, REQUIREMENTS_TEMPLATE, type RequirementsEffect, type RequirementsState, type RequirementsTab } from './requirements';
import { qrLines } from './qr';
import { featureViews, readFeatureRecord, type FeatureId, type FeatureView } from '../features';
import { openSettings, type SettingsAccount, type SettingsEffect, type SettingsState } from './settings';
import { DEFAULT_THEME, type ThemeName } from './theme';
import type { DeskAccount, DeskAccountLimits, DeskItem, DeskLoginProgress, DeskTerminalMessage } from './types';
import { concurrentUsage, concurrentUsageText, freshConcurrentNotices } from './concurrent-usage';
import { accountSprite, sessionLimits, usageAccounts, usageScreen, usageSpriteKey } from './usage';
import { autoNotice, cachedNotice } from '../update-runtime';
import { isOwnEnvName, readEnv } from '@jangseung/spec/env';

/** 사이드바를 새로 받는 주기 */
const POLL_MS = 1_500;
/** 목록이 그대로여도 다시 그리는 주기(마지막 활동 "N분 전"이 낡지 않게) */
const CLOCK_MS = 30_000;
/** 사용량을 새로 받는 주기(#889). 스튜디오가 계정마다 최소 간격(Claude 10분)을 지키므로 이보다 자주 묻지 않는다 */
const USAGE_POLL_MS = 60_000;
/** 화면을 다시 그리는 최소 간격 */
const FRAME_MS = 30;
/** 미리보기를 묻기 전에 기다리는 시간(쓰는 동안 매 글자 묻지 않게) */
const PREVIEW_DELAY_MS = 300;
/** 살아 있거나 칸에 남은 셸 칸의 상한(ADR-375) */
const MAX_SHELLS = 16;
/** 가려진 탭에서 해석기와 통로를 두고 있는 세션 수의 상한. 넘으면 오래 안 본 탭부터 버린다(다시 열면 최근 출력을 다시 받는다) */
const MAX_HIDDEN_SESSIONS = 12;
/** 해석이 밀린 양: 셸은 SHELL_PAUSE를 넘으면 멈추고 SHELL_RESUME 아래에서 잇는다. 세션은 SESSION_REPLAY를 넘으면 통로를 다시 연다 */
const SHELL_PAUSE = 4 * 1024 * 1024;
const SHELL_RESUME = 1024 * 1024;
const SESSION_REPLAY = 16 * 1024 * 1024;
/** 통로를 다시 열면 스튜디오가 최근 출력을 다시 보낸다. 그동안 그 칸의 해석기가 내는 질의 응답은 CLI에 보내지 않는다(ADR-177 4) */
const REPLAY_QUIET_MS = 500;
/** 통로가 끊기면 다시 여는 간격 */
const RECONNECT_MS = 2_000;
/** 조각 끝의 Esc가 방향키의 앞인지 기다리는 시간. 지나면 Esc 하나로 본다 */
const ESC_WAIT_MS = 25;
/** 작업 글을 넣기 전에 막 뜬 CLI가 붙여넣기 표지를 켜기를 기다리는 시간(#894) */
const WORK_PASTE_WAIT_MS = 3_000;
/** 창 크기를 끌어 바꾸는 동안 스튜디오에 알리는 것을 미루는 시간(칸 안 해석기는 바로 맞춘다) */
const RESIZE_SETTLE_MS = 150;
/** 터미널로 띄울 수 있는 AI. 스튜디오 routed-session.ts의 terminalBackends와 같은 기준이다(desk가 붙는 launch는 이 컴퓨터 방식) */
const TERMINAL_BACKENDS: readonly string[] = ['claude-code', 'codex', 'api'];

/**
 * 새 요청에서 고를 것(#885). 규칙대로, 그리고 CLI마다 하나씩이다. 한 CLI에 계정이 둘 이상이면 그 CLI 대신 계정마다 하나씩 두고
 * (`백엔드@계정id`, 기본 계정은 백엔드 이름 그대로), 화면 이름에 계정 이름을 붙인다
 */
function promptChoices(backends: readonly string[], accounts: readonly DeskAccount[]): { choices: string[]; labels: Record<string, string> } {
  const choices = ['rules'];
  const labels: Record<string, string> = {};
  for (const backend of backends) {
    const mine = accounts.filter((account) => account.backend === backend);
    if (mine.length <= 1) {
      choices.push(backend);
      continue;
    }
    for (const account of mine) {
      const choice = account.id === backend ? backend : `${backend}@${account.id}`;
      choices.push(choice);
      labels[choice] = `${backendLabel(backend)} · ${account.name}`;
    }
  }
  return { choices, labels };
}
/** 사람이 손대야 하는 상태. 이리로 바뀌면 알린다(#864) */
const WAITING: readonly string[] = ['권한 대기', '답 기다림', '승인 대기', '입력 필요'];
/** 작업 중에서 이리로 바뀌면 끝났다고 알린다 */
const SETTLED: readonly string[] = ['CLI 대기', '쉼'];
/** 게이트 판정이 이리로 바뀌면 알린다. 값은 알림 문구 */
const GATE_NOTICE: Record<string, string> = { 실패: '검증 실패', '확인 필요': '확인 필요', 통과: '검증 통과' };
/** 이어서 작업한 세션이 아직 켜지지 않은 상태 */
const NOT_READY: readonly string[] = ['stopped', 'booting'];
/** 한 번에 내는 OS 알림의 상한(여럿이 한꺼번에 바뀌어도 알림이 쏟아지지 않게) */
const MAX_OS_NOTICES = 3;
/** 같은 세션의 같은 알림을 이 안에 다시 내지 않는다(#956: 오류가 켜기를 다시 해 보는 사이 두 번 났다) */
const NOTICE_REPEAT_MS = 120_000;
/** 카드 화면에서 키를 누른 뒤 이만큼은 카드 순서를 바꾸지 않는다(#922) */
const HOLD_ORDER_MS = 5_000;
/** 휠 한 칸에 옮기는 줄 수 */
const WHEEL_LINES = 3;

// 밖 터미널의 bracketed paste를 켜서 붙여넣기를 표지로 받는다(붙인 글 안의 Ctrl-b를 명령으로 보지 않게, #860)
const ENTER_SCREEN = '\x1b[?1049h\x1b[?2004h\x1b[H\x1b[2J';
const LEAVE_SCREEN = '\x1b[?2026l\x1b[0m\x1b[?25h\x1b[?2004l\x1b[?1049l';
// 마우스는 누름·뗌·휠(1000)을 SGR 꼴(1006)로 받는다. 끌기(1002)는 받지 않는다(#874)
// 1002: 단추를 누른 채 움직임도 받는다(칸 안에서 끌어 글을 고르고, CLI가 움직임 추적을 켰으면 넘긴다)
const MOUSE_ON = '\x1b[?1000h\x1b[?1002h\x1b[?1006h';
const MOUSE_OFF = '\x1b[?1006l\x1b[?1002l\x1b[?1000l';
/** 두 번 누르기로 보는 사이(같은 칸) */
const DOUBLE_PRESS_MS = 400;
// 창이 포커스를 잃고 얻는 것(1004)을 받아 그동안 움짤을 멈춘다(#902)
const FOCUS_ON = '\x1b[?1004h';
const FOCUS_OFF = '\x1b[?1004l';
const FOCUS_EVENT = /\x1b\[([IO])/g;
/** 읽어 둔 무작위 그림의 상한(오래된 것부터 버린다) */
const SPRITE_CACHE = 64;
/** 로그인이 끝났는지 묻는 간격(#890) */
const LOGIN_POLL_MS = 1_500;
/** 여러 AI 비교에 진행 중인 참가자가 있으면 다시 받는 간격(#892) */
const FLEET_POLL_MS = 3_000;

/** 카드 그림을 그림 폴더에서 고르는 곳(#902). 테스트에서는 가짜를 넣는다 */
export interface SpriteCatalog {
  /** 세션 id에 맞는 그림: 그 id 이름의 그림, 그다음 random이면 폴더에서 무작위. 없으면 sprite가 없다. 읽지 못했으면 warning */
  pick(id: string): { sprite?: Sprite; warning?: string };
  /**
   * 그림 폴더 안의 그 파일(계정에 고른 그림, #889·#890). 폴더 기준 상대 경로이고(하위 폴더 포함), 그림 폴더에서 찾은 파일 목록에 있을 때만 읽는다
   * (링크·숨은 파일·폴더 밖은 목록에 들지 않는다). 없거나 읽지 못하면 warning
   */
  file?(name: string): { sprite?: Sprite; warning?: string };
}

/** 그림 폴더의 그림 목록. 시작할 때 목록만 읽고, 그림은 처음 보일 때 읽는다 */
export function folderCatalog(dir: string, options: { random: boolean }): SpriteCatalog {
  // 목록은 늘 읽는다: 계정 그림도 이 목록에 있는 파일만 읽는다(링크·숨은 파일·폴더 밖은 목록에 들지 않는다)
  let files = scanSprites(dir);
  const cache = new Map<string, Sprite | null>();
  return {
    pick(id) {
      const named = loadSprite(dir, [id]);
      if (named) return { sprite: named };
      const file = options.random ? pickSprite(id, files) : undefined;
      return file ? read(file) : {};
    },
    file(name) {
      // desk를 띄운 뒤 넣은 그림일 수 있다. 목록에 없으면 한 번 다시 읽는다
      if (!files.includes(name)) files = scanSprites(dir);
      if (!files.includes(name)) return { warning: `계정 그림 ${name}가 그림 폴더에 없습니다` };
      return read(name);
    },
  };

  function read(file: string): { sprite?: Sprite; warning?: string } {
    if (cache.has(file)) {
      const known = cache.get(file);
      return known ? { sprite: known } : {};
    }
    if (cache.size >= SPRITE_CACHE) cache.delete(cache.keys().next().value!);
    try {
      const sprite = readSprite(join(dir, file));
      cache.set(file, sprite);
      return { sprite };
    } catch (error) {
      cache.set(file, null);
      return { warning: `그림 ${file}를 읽지 못했습니다: ${messageOf(error)}` };
    }
  }
}

/** 설정 화면이 부르는 스튜디오 API(#890) */
export type SettingsClient = Pick<StudioClient, 'accounts' | 'rules' | 'preview' | 'addAccount' | 'updateAccount' | 'removeAccount' | 'accountStatus' | 'startLogin' | 'loginProgress' | 'cancelLogin' | 'saveRules' | 'phone' | 'setPhoneEnabled' | 'phonePairing' | 'cancelPhonePairing' | 'revokePhone'>;

/** 설정 화면이 쓰는 바깥(#890): 스튜디오 API, desk.json, 그림 폴더, 브라우저. 테스트에서는 가짜를 넣는다 */
export interface SettingsHost {
  client: SettingsClient;
  loadConfig(): DeskConfig;
  /** 받은 값만 desk.json에 쓴다. 실패하면 던진다 */
  saveConfig(patch: DeskConfig): void;
  /** 켜고 끄는 기능의 지금 값과 알릴 것(ADR-383). experimental은 붙은 서버가 알려 준 값이다. 부를 때마다 파일을 다시 읽는다 */
  features?(experimental: boolean | undefined): { rows: FeatureView[]; notes: string[] };
  /** 그림 폴더의 그림 파일(폴더 기준 상대 경로) */
  spriteFiles(): string[];
  /** 그림 폴더의 파일 하나를 읽는다. 목록에 없거나 읽지 못하면 던진다 */
  readSprite(file: string): Sprite;
  /** 주소를 이 컴퓨터의 브라우저로 연다(http·https만 넘긴다) */
  openUrl(url: string): void;
}

/** 탐색형 QA가 도는 동안 상태를 다시 받는 주기(웹 화면과 같다, #916) */
const QA_POLL_MS = 1_200;

/** 작업 나누기 화면이 열려 있는 동안 계획을 다시 받는 주기 */
const PLANS_POLL_MS = 2_000;
/** 에이전트 안(#1411)이 열려 있는 동안 활동 기록을 다시 받는 간격 */
export const INSIDE_POLL_MS = 1_500;

/** 요구사항·문서 화면이 부르는 스튜디오 API(#894). DeskClient에 없으면(옛 손님) 부를 때 실패로 알린다 */
type RequirementsCall = 'requirements' | 'tests' | 'docs' | 'doc' | 'saveDoc' | 'projectStatus' | 'verifyRequirement' | 'clearVerification' | 'applyRequirements';

/** 요구사항·문서 화면이 쓰는 편집기(#894). 테스트에서는 가짜를 넣는다 */
export interface RequirementsHost {
  /** 파일 하나를 편집기로 열고 끝날 때까지 기다린다. 편집기의 끝 값(0이면 정상)을 돌려준다. 그동안 desk는 화면과 raw 모드를 내려놓는다 */
  editor(file: string): number;
  /** 고칠 글을 잠깐 두는 폴더(없으면 시스템 임시 폴더) */
  tmpDir?: string;
}

/** $VISUAL, $EDITOR, 없으면 vi(git과 같다)로 연다. 편집기 값에 인자가 있을 수 있어 셸로 띄우고, 파일 이름은 셸 글에 잇지 않고 인자로 넘긴다 */
function systemEditor(env: NodeJS.ProcessEnv): (file: string) => number {
  const editor = env.VISUAL?.trim() || env.EDITOR?.trim() || 'vi';
  return (file) => spawnSync('/bin/sh', ['-c', `${editor} "$1"`, 'sh', file], { stdio: 'inherit' }).status ?? 1;
}

/** 이 컴퓨터의 브라우저로 연다. 셸을 거치지 않고 주소를 인자 하나로 넘긴다 */
function openInBrowser(url: string): void {
  const command = process.platform === 'darwin' ? 'open' : 'xdg-open';
  const child = execFile(command, [url], { timeout: 10_000 }, () => {});
  child.unref();
}

/** 브라우저로 열어도 되는 주소: http·https만 */
export function browsable(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:';
  } catch {
    return false;
  }
}

export interface DeskOptions {
  port?: number;
  /** 인증을 켠 원격 스튜디오의 주소(--url, JANGSEUNG_URL). 주면 로그인하고 이 컴퓨터의 로컬 토큰은 쓰지 않는다 */
  url?: string;
  /** false면 벨과 OS 알림을 내지 않는다(--no-notify). 설정 파일보다 앞선다. 사이드바 표시와 아래 줄 알림은 그대로다 */
  notify?: boolean;
  /** false면 마우스를 받지 않는다(--no-mouse). 설정 파일보다 앞선다 */
  mouse?: boolean;
}

/** 셸 칸의 가상 터미널에서 desk가 쓰는 부분(node-pty와 같은 꼴, #873) */
export interface ShellPty {
  write(data: string): void;
  resize(cols: number, rows: number): void;
  kill(signal?: string): void;
  /** 해석이 밀리면 출력을 잠시 멈춘다(ADR-375) */
  pause(): void;
  resume(): void;
  onData(listener: (data: string) => void): unknown;
  onExit(listener: (event: { exitCode: number; signal?: number }) => void): unknown;
}
/** 셸 칸의 가상 터미널을 띄우는 자리(테스트가 가짜를 끼운다) */
export type SpawnShell = (file: string, args: string[], options: { name: string; cols: number; rows: number; cwd: string; env: Record<string, string> }) => ShellPty | Promise<ShellPty>;

const spawnWithNodePty: SpawnShell = async (file, args, options) => {
  // 스튜디오의 세션 터미널(packages/sandbox host-terminal)과 같은 가상 터미널 모듈이다. 셸 칸을 열 때만 읽는다
  const pty = await import('@lydell/node-pty');
  return pty.spawn(file, args, options);
};

/**
 * 셸 칸에 넘길 환경. desk의 환경에서 JANGSEUNG_와 옛 이름 B_STUDIO_로 시작하는 것을 모두 뺀다(옛 이름도 읽는 동안은 옛 이름 아래에도 같은 값이 있다):
 * 관문·MCP·인증 토큰과 비밀(JANGSEUNG_GATE_TOKEN, JANGSEUNG_GATEWAY_TOKEN, JANGSEUNG_MCP_TOKEN, JANGSEUNG_AUTH_*, JANGSEUNG_SECRET_* …)이 이 이름 아래 있고,
 * 셸 칸은 관문 밖이다. desk를 세션 터미널 안에서 띄웠을 때 그 세션의 토큰이 관문 밖 셸로 새지 않게 한다
 */
export function shellEnvOf(env: Record<string, string | undefined>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(env)) {
    if (value === undefined || isOwnEnvName(name)) continue;
    out[name] = value;
  }
  return { ...out, TERM: 'xterm-256color', COLORTERM: 'truecolor' };
}

/** 지금 변경 화면의 의견을 읽고 쓰는 곳(#924, 실제로는 desk-comments.json, 없으면 desk를 띄운 동안만 메모리에 둔다) */
export interface DeskCommentStore {
  load(sessionId: string): DeskComment[];
  /** 사람에게 알릴 것이 있으면 그 글을 준다 */
  save(sessionId: string, comments: readonly DeskComment[]): string | void;
}

/** 파일 없이 desk를 띄운 동안만 의견을 든다(테스트와 설정 폴더가 없는 손님) */
function memoryComments(): DeskCommentStore {
  const kept = new Map<string, DeskComment[]>();
  return { load: (id) => [...(kept.get(id) ?? [])], save: (id, comments) => void kept.set(id, [...comments]) };
}

/** 배치를 읽고 쓰는 곳(실제로는 desk-state.json, 테스트에서는 메모리) */
export interface DeskLayoutStore {
  load(): DeskLayout | undefined;
  save(layout: DeskLayout): void;
}

export interface DeskAppOptions {
  /** 메모(#1982, 앞글쇠 다음 b)를 남길 곳. version은 jangseung 판, env는 가릴 비밀 값과 홈 경로를 읽는다. 없으면 남기지 않는다 */
  notes?: { store: DeskNoteStore; version?: string; env?: NodeJS.ProcessEnv; appRoot?: string };
  /** 쓰던 요청 글을 남기는 곳(실제로는 desk-drafts.json). 없으면 남기지 않는다 */
  draftStore?: DeskDraftStore;
  /** 쓰던 글 저장을 미루는 시간(ms). 기본 300 */
  draftDebounceMs?: number;
  /** 글 하나를 남기는 상한(바이트). 기본 64KiB. 테스트가 작게 줄인다 */
  draftMaxBytes?: number;
  notify?: boolean;
  /** 서버가 실험 기능을 켜고 떴는가(ADR-200). false면 작업 나누기·여러 AI 비교를 열지 않는다. 모르면 숨기지 않는다 */
  experimental?: boolean;
  /** false면 작업이 끝났을 때 벨·OS 알림을 내지 않는다(#922). 표시는 그대로다 */
  notifyDone?: boolean;
  /** false면 권한·질문·입력 필요일 때 벨·OS 알림을 내지 않는다(#922). 표시는 그대로다 */
  notifyInput?: boolean;
  /** false면 밖 터미널의 마우스를 켜지 않는다 */
  mouse?: boolean;
  /** false면 칸 안에서 끌거나 두 번 눌러도 글을 고르지 않는다(기본 켬) */
  copyOnSelect?: boolean;
  /** false면 칸의 24비트 색을 256색으로 낮춰 그린다 */
  truecolor?: boolean;
  /** desk 자신의 색 팔레트(#887). 없으면 dark */
  theme?: ThemeName;
  /** 카드 그림(세션 id·AI 이름·default 차례로 찾는다). 없으면 desk의 기본 그림 */
  sprites?: Record<string, Sprite>;
  /** 이름 붙인 그림이 없는 세션의 그림을 고르는 곳(#902). 없으면 기본 그림 */
  spriteCatalog?: SpriteCatalog;
  /** false면 움짤을 움직이지 않는다 */
  animate?: boolean;
  /** 그림을 그리는 법: kitty(Ghostty·kitty의 그래픽)·blocks(반칸 블록, 기본) */
  graphics?: GraphicsMode;
  /** 설정한 앞글쇠(없으면 Ctrl-b) */
  prefix?: DeskPrefix;
  /** 앞글쇠를 누른 동안 입력 소스를 영문으로 바꾼다(기본 끔) */
  prefixAscii?: boolean;
  /** 입력 소스를 바꾸는 곳을 연다. 켰을 때만 부르고, 쓸 수 없으면 던진다. 없으면 바꾸지 않는다 */
  inputSources?: () => Promise<InputSources>;
  layoutStore?: DeskLayoutStore;
  /** 탭까지 읽고 쓰는 곳(ADR-375). 있으면 layoutStore 대신 쓴다(이 저장소가 옛 배치 파일도 함께 쓴다) */
  tabsStore?: DeskTabsStore;
  /** 지금 변경 화면의 의견(#924) */
  commentStore?: DeskCommentStore;
  /** 시작할 때 아래 줄에 보일 설정 알림(잘못된 값) */
  warnings?: string[];
  /** 시작할 때 아래 줄에 보일 새 판 알림 한 줄(기록에 남은 것, 네트워크 없이 읽는다) */
  updateNotice?: string;
  /** 셸 칸을 띄우는 자리(기본은 node-pty, #873) */
  spawnShell?: SpawnShell;
  /** 셸 칸을 desk와 떼어 드는 곳. 없으면 desk가 직접 들고, 그 셸은 desk와 함께 끝난다 */
  keep?: ShellKeep;
  /** 셸 칸에 넘길 환경의 바탕(기본은 desk의 환경. JANGSEUNG_로 시작하는 것은 뺀다) */
  shellEnv?: Record<string, string | undefined>;
  /** 셸 칸의 폴더(기본은 desk를 띄운 폴더) */
  shellCwd?: string;
  /** 되살릴 칸이 없으면 첫 칸에 지금 폴더(shellCwd)의 셸을 연다. 새 탭과 새 칸도 셸로 시작한다 */
  firstShell?: boolean;
  /** 새 요청이 지금 폴더(shellCwd)를 먼저 본다. 원격 스튜디오면 그 컴퓨터의 폴더가 아니라서 끈다 */
  openHere?: boolean;
  /** Docker가 답하는가. 새 요청을 열 때마다 묻는다. 없으면 묻지 않는다 */
  dockerReady?: () => Promise<boolean>;
  /** 등록할 폴더의 결과를 브랜치로 받을 수 없으면 그 까닭. 이 컴퓨터의 폴더일 때만 준다 */
  repositoryNote?: (folder: string, hasSpec: boolean) => Promise<string | undefined>;
  /** jangseung exec가 붙는 소켓을 여는 폴더. 없으면 열지 않는다(테스트는 임시 폴더를 준다) */
  execDir?: string;
  /** 셸 통합용 임시 파일을 만드는 폴더(기본은 시스템 임시 폴더) */
  shellTmp?: string;
  /** 설정 화면(#890). 없으면 Ctrl-b g가 열 수 없다고 알린다 */
  settings?: SettingsHost;
  /** AI 계정(#885). 계정에 고른 그림을 그 계정 세션의 카드에 쓴다 */
  accounts?: DeskAccount[];
  /** 주소를 이 컴퓨터의 브라우저로 여는 곳(작업 나누기의 추적 이슈, #893). 없으면 열 수 없다고 알린다 */
  openUrl?: (url: string) => void;
  /** 요구사항·문서 화면의 편집기(#894). 없으면 $VISUAL·$EDITOR·vi */
  requirements?: RequirementsHost;
}

/** desk가 부르는 스튜디오 API(테스트에서는 가짜를 넣는다) */
export type DeskClient = Pick<StudioClient, 'agents' | 'projects' | 'accounts' | 'rules' | 'preview' | 'start' | 'open' | 'resize' | 'input' | 'stream' | 'stop' | 'resume' | 'rename'> &
  /** 셸 칸에서 claude를 쳤을 때 세션을 만든다. 없으면 만들 수 없다고 알린다 */
  { createSession?: StudioClient['createSession'] } &
  /** 사용량(#889). 없으면 사용량을 묻지 않는다 */
  { limits?: StudioClient['limits'] } &
  /** 서버의 실험 기능 스위치(ADR-200). 없으면 모르는 것으로 보고 실험 화면을 숨기지 않는다 */
  { serverExperimental?: StudioClient['serverExperimental'] } &
  /** 오늘·최근 7일 쓴 양(#925). 없으면 묻지 않는다 */
  { spend?: StudioClient['spend'] } &
  /** 기록 화면과 세션 자세히(#891). 없으면 그 화면에서 할 수 없다고 알린다 */
  Partial<Pick<StudioClient, RecordsCall>> &
  /** 작업 나누기(#893). 없으면 Ctrl-b t가 열 수 없다고 알린다 */
  Partial<Pick<StudioClient, PlansCall>> &
  /** 요구사항·문서 화면(#894). 없으면 그 화면에서 할 수 없다고 알린다 */
  Partial<Pick<StudioClient, RequirementsCall>> &
  /** 여러 AI 비교(#892). 없으면 Ctrl-b f가 열 수 없다고 알린다 */
  Partial<Pick<StudioClient, FleetsCall>> &
  /** 실행·미리보기·저장소 화면(#895). 없으면 그 화면에서 할 수 없다고 알린다 */
  Partial<Pick<StudioClient, RuntimeCall>> &
  /** 폴더 열기(#916). 없으면 그 화면에서 할 수 없다고 알린다 */
  Partial<Pick<StudioClient, FolderCall>> &
  /** 지금 변경(#924). 없으면 그 화면에서 할 수 없다고 알린다 */
  Partial<Pick<StudioClient, ChangesCall>> &
  /** 에이전트 안의 활동 기록(#1411). 없으면(옛 손님) 그 화면이 까닭을 적는다 */
  Partial<Pick<StudioClient, 'agentActivity'>> &
  /** 목록 통로(#923). 없으면 지금처럼 POLL_MS마다 묻는다 */
  Partial<Pick<StudioClient, 'agentsStream'>>;

/** 지금 변경 화면이 부르는 스튜디오 API(#924) */
type ChangesCall = 'liveChanges';

/** 실행 화면이 부르는 스튜디오 API(#895) */
/** 폴더 열기가 부르는 스튜디오 API(#916) */
type FolderCall = 'folders' | 'proposeFolder' | 'registerFolder' | 'removeProject' | 'relinkProject';

type RuntimeCall = 'sessionEvents' | 'setService' | 'boot' | 'previewUrl' | 'submission' | 'repository' | 'exploreQa' | 'startExploreQa' | 'stopExploreQa' | 'saveExploreQa' | 'artifactUrl';

/** 여러 AI 비교 화면이 부르는 스튜디오 API(#892) */
type FleetsCall = 'fleets' | 'fleet' | 'createFleet' | 'chooseFleetWinner' | 'deleteFleet';

/** 작업 나누기 화면이 부르는 스튜디오 API(#893) */
type PlansCall = 'plans' | 'plan' | 'createPlan' | 'createFilePlan' | 'answerPlanTask' | 'approvePlan' | 'rejectPlan' | 'deletePlan' | 'resumePlan' | 'laneBackends' | 'setLane';

/** 기록 화면과 세션 자세히가 부르는 스튜디오 API(#891) */
type RecordsCall =
  | 'allowCheckChanges'
  | 'routingStats'
  | 'tokenReport'
  | 'session'
  | 'checkpointPatch'
  | 'checkpointEvidence'
  | 'restoreCheckpoint'
  | 'reverify'
  | 'deleteSession'
  | 'exportPreview'
  | 'exportSession'
  | 'reviewRound'
  | 'resolveFinding';

/** desk가 쓰는 터미널 입출력. 실제로는 process.stdin·stdout이다 */
export interface DeskIo {
  write(data: string): void;
  size(): { cols: number; rows: number };
  onInput(listener: (chunk: string) => void): void;
  onResize(listener: () => void): void;
  setRaw(on: boolean): void;
  /** 신호·처리 못 한 예외에서도 화면을 되돌리게 건다(테스트에서는 없다) */
  guard?(restore: () => void, stop: (code: number) => void): void;
}

function processIo(): DeskIo {
  return {
    write: (data) => process.stdout.write(data),
    size: () => ({ cols: process.stdout.columns || 80, rows: process.stdout.rows || 24 }),
    onInput: (listener) => {
      process.stdin.setEncoding('utf8');
      process.stdin.on('data', listener);
      process.stdin.resume();
    },
    onResize: (listener) => process.stdout.on('resize', listener),
    setRaw: (on) => {
      try {
        process.stdin.setRawMode(on);
      } catch {
        // 이미 닫힌 입력
      }
      // 편집기를 띄웠다 돌아오면(#894) 멈춰 둔 입력을 다시 받는다
      if (on) process.stdin.resume();
      else process.stdin.pause();
    },
    guard: (restore, stop) => {
      process.once('exit', restore);
      const fatal = (error: unknown) => {
        restore();
        console.error(`jangseung desk가 멈췄습니다: ${error instanceof Error ? (error.stack ?? error.message) : String(error)}`);
        process.exit(1);
      };
      process.on('uncaughtException', fatal);
      process.on('unhandledRejection', fatal);
      for (const signal of ['SIGTERM', 'SIGHUP'] as const) process.once(signal, () => stop(0));
    },
  };
}

export async function desk(options: DeskOptions, env: NodeJS.ProcessEnv = process.env): Promise<number> {
  if (!process.stdin.isTTY || !process.stdout.isTTY) {
    console.error('jangseung desk는 터미널에서 실행합니다(입력과 출력이 터미널이어야 합니다)');
    return 2;
  }
  const dir = deskConfigDir(env);
  const url = options.url ?? readEnv(env, 'JANGSEUNG_URL')?.trim() ?? '';
  let client: StudioClient;
  let first: DeskState['items'];
  /** 이 컴퓨터의 스튜디오에 붙었으면 그 자리. 켠 기능의 기록이 이 서버의 것인지 가린다 */
  let local: { socket?: string; port?: number } | undefined;
  if (url) {
    if (options.port !== undefined) {
      console.error('--port는 --url과 함께 쓰지 않습니다(주소에 포트가 들어 있습니다)');
      return 2;
    }
    const remote = await connectRemote(url, { env, configDir: dir, say: (line) => console.error(line) });
    if ('error' in remote) {
      console.error(remote.error);
      return remote.code;
    }
    client = remote.client;
    first = remote.first.items;
  } else {
    const found = await findStudio(env, options);
    if ('error' in found) {
      console.error(found.error);
      return 1;
    }
    client = new StudioClient(found);
    local = found.socket === undefined ? { port: Number(new URL(found.origin).port) } : { socket: found.socket };
    try {
      first = (await client.agents()).items;
    } catch (error) {
      console.error(`스튜디오(${client.address})에 닿지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
      console.error('`jangseung launch`로 띄운 뒤 다시 실행하세요. 다른 포트면 --port를 주세요');
      return 1;
    }
  }
  const { config, warnings } = loadDeskConfig(dir);
  const initialNotice = cachedNotice(env);
  // 카드 그림: 그림 폴더의 AI 이름별 그림과 default(#887), 그 밖에는 세션마다 그림 폴더에서 무작위(#902)
  const spriteSetting = config.sprites ?? 'random';
  const sprites: Record<string, Sprite> = {};
  if (spriteSetting !== 'off') {
    // `subagent`는 서브에이전트 카드의 그림(에이전트 안 화면)
    for (const name of ['claude-code', 'codex', 'gemini', 'default', 'subagent']) {
      const sprite = loadSprite(spriteDir(dir), [name], warnings);
      if (sprite) sprites[name] = sprite;
    }
  }
  // 계정 그림(#890)을 카드에 쓰려고 계정 목록을 받는다. 옛 스튜디오면 없다
  const accounts = await client.accounts().catch((): DeskAccount[] => []);
  // 실험 기능을 끈 서버면 실험 화면(작업 나누기·여러 AI 비교)을 숨긴다(ADR-200). 묻지 못하면 모르는 것으로 둔다(숨기기만 하는 것이라 경계가 아니다)
  const experimental = await client.serverExperimental().catch((): undefined => undefined);
  const folder = spriteDir(dir);
  let knownSprites: string[] = [];
  const settings: SettingsHost = {
    client,
    loadConfig: () => loadDeskConfig(dir).config,
    saveConfig: (patch) => saveDeskConfig(dir, patch),
    features: (experimental) => {
      const { chosen, notes, missing } = loadFeatures(dir);
      const record = local ? readFeatureRecord(launchDir(env), local) : undefined;
      return {
        rows: featureViews({ env, chosen, experimental, remote: !local, ...(record ? { record } : {}) }),
        notes: [
          ...(missing ? ['desk.json이 아직 없어 기본값입니다. 바꾸면 만듭니다.'] : []),
          ...notes,
          ...(!local || record ? [] : ['이 스튜디오는 켠 기능의 기록이 없어(옛 판이거나 직접 띄움) 그 서버의 값을 씁니다. 바꾼 값은 jangseung으로 다시 띄운 뒤부터 적용됩니다.']),
        ],
      };
    },
    spriteFiles: () => (knownSprites = scanSprites(folder)),
    readSprite: (file) => {
      // 목록(링크·숨은 파일·폴더 밖은 들지 않는다)에 있는 파일만 읽는다
      if (!knownSprites.includes(file)) throw new Error('그림 폴더에 없는 파일입니다');
      return readSprite(join(folder, file));
    },
    openUrl: openInBrowser,
  };
  const keep = await ShellKeep.start(deskExecDir(env));
  const app = new DeskApp(client, first, processIo(), {
    keep,
    settings,
    openUrl: openInBrowser,
    requirements: { editor: systemEditor(env) },
    accounts,
    experimental,
    // 명령 인자가 설정 파일보다 앞선다
    notify: options.notify ?? config.notify ?? true,
    notifyDone: config.notifyDone ?? true,
    notifyInput: config.notifyInput ?? true,
    mouse: options.mouse ?? config.mouse ?? true,
    copyOnSelect: config.copyOnSelect ?? true,
    truecolor: colorDepth(env, config.color) === 'truecolor',
    ...(config.theme ? { theme: config.theme } : {}),
    sprites,
    ...(spriteSetting === 'off' ? {} : { spriteCatalog: folderCatalog(spriteDir(dir), { random: spriteSetting === 'random' }) }),
    animate: config.animate ?? true,
    graphics: graphicsMode(env, config.graphics),
    ...(config.prefix ? { prefix: config.prefix } : {}),
    prefixAscii: config.prefixAscii ?? false,
    inputSources: () => systemInputSources(env),
    tabsStore: createTabsStore(dir, { load: () => loadDeskLayout(dir), save: (layout) => saveDeskLayout(dir, layout) }),
    draftStore: createDraftStore(dir),
    notes: { store: createNoteStore(dir), appRoot: join(import.meta.dirname, '../../../..'), version: cliVersion(join(import.meta.dirname, '../../../..')), env },
    commentStore: { load: (id) => loadComments(dir, id), save: (id, comments) => saveComments(dir, id, comments) },
    warnings,
    execDir: deskExecDir(env),
    firstShell: true,
    // 원격 스튜디오의 폴더와 Docker는 이 컴퓨터의 것이 아니다
    ...(url ? {} : { openHere: true, dockerReady, repositoryNote }),
    ...(initialNotice ? { updateNotice: initialNotice } : {}),
  });
  // 기록이 낡았으면 뒤에서 한 번 확인한다(상한 3초). 화면을 막지 않고, 새 판이 새로 알려졌을 때만 아래 줄에 알린다
  void autoNotice(env).then((line) => {
    if (line && line !== initialNotice) app.announce(line);
  });
  const code = await app.run();
  if (app.exitWarning) console.error(app.exitWarning);
  return code;
}

/** 셸 칸 하나. exec는 셸 통합 표지를 받는 셸에만 있다 */
interface ShellEntry {
  pty?: ShellPty;
  ended: boolean;
  dir: string;
  /** desk가 직접 든다: desk와 함께 끝난다 */
  own: boolean;
  /** 떼어 든 셸의 이름 */
  key?: string;
  /** 떼어 든 셸에 아직 붙지 않았다. 칸이 보일 때 그 크기로 붙는다 */
  attach?: (size: Size) => void;
  /** 다른 desk의 크기를 따르는 셸이다 */
  other?: Size;
  exec?: ShellExec;
  /** 사람이 스크립트에 열어 둔 칸인가. 오직 desk의 키 처리(scriptOpen)만 바꾼다. 디스크에 남기지 않고 셸이 끝나면 닫힌다 */
  scriptOpen?: boolean;
  /** 셸 통합용 임시 파일을 지운다 */
  cleanup?: () => void;
}

export class DeskApp {
  readonly #client: DeskClient;
  readonly #io: DeskIo;
  #state: DeskState;
  readonly #panes = new Map<string, PaneTerminal>();
  readonly #notes = new Map<string, string>();
  /** 칸마다 마지막으로 스튜디오에 알린 터미널 크기 */
  readonly #sizes = new Map<string, string>();
  /** 터미널이 끝났거나 열지 못한 세션. 사람이 다시 고를 때(Ctrl-b Enter)까지 열기·크기를 보내지 않는다 */
  readonly #closed = new Set<string>();
  #pendingTimer: NodeJS.Timeout | undefined;
  #resizeTimer: NodeJS.Timeout | undefined;
  #polling = false;
  /** 목록 통로(#923)가 목록을 보내 주는 중이다. 그동안은 묻지 않는다 */
  #agentsLive = false;
  #agentsAbort: AbortController | undefined;
  #agentsRetry: NodeJS.Timeout | undefined;
  /** 마지막으로 받은 목록(같은 목록이면 다시 그리지 않는다) */
  #itemsKey = '';
  /** 같은 목록만 와도 "N분 전" 같은 글이 낡지 않게 가끔 다시 그린다 */
  #clockTimer: NodeJS.Timeout | undefined;
  #prevFrame: string[] = [];
  #frameTimer: NodeJS.Timeout | undefined;
  #pollTimer: NodeJS.Timeout | undefined;
  #usageTimer: NodeJS.Timeout | undefined;
  /** 사용량을 묻는 중(앞 요청이 끝나기 전에 또 묻지 않는다) */
  #usageFetching = false;
  #previewTimer: NodeJS.Timeout | undefined;
  /** 칸마다 따로 연 터미널 통로. 칸 하나를 열고 닫아도 다른 칸의 통로와 화면은 그대로다(#863) */
  readonly #streams = new Map<string, { controller: AbortController; timer?: NodeJS.Timeout }>();
  /** 칸마다 최근 출력을 다시 받는 동안(질의 응답을 CLI에 보내지 않는 때)의 끝 */
  readonly #quietUntil = new Map<string, number>();
  readonly #notify: boolean;
  /** 끝남·손댈 상태 알림을 따로 끈다(#922). 설정 화면에서 바꾸면 바로 적용한다 */
  #notifyDone: boolean;
  #notifyInput: boolean;
  /** 마지막으로 키를 받은 때(카드를 고르는 동안 순서를 지키려고, #922) */
  #lastKeyAt = 0;
  /** 세션마다 지난번에 본 상태·게이트(바뀐 것을 알리려고 둔다). 처음 받은 목록은 알리지 않고 여기에 적기만 한다 */
  readonly #last = new Map<string, { status: string; gate?: string }>();
  /** 세션마다 마지막으로 낸 알림 문구와 때(#956). 같은 알림이 잇달아 나지 않게 한다 */
  readonly #noticed = new Map<string, { what: string; at: number }>();
  /** 방금 새 요청으로 만든 세션(#956). 목록에 나오면 고른다(카드 화면과 머리가 그 스페이스를 따라간다) */
  #follow: string | undefined;
  /** 이어서 작업을 보낸 세션. 켜지면 칸을 다시 연다 */
  readonly #resuming = new Set<string>();
  /** 칸 안 CLI가 벨을 울린 세션(칸 머리에 보이고, 그 칸을 고르면 지운다) */
  readonly #bells = new Set<string>();
  /** 이미 알린 동시 실행 한도 창(계정·창 종류·초기화 시각). 같은 창은 한 번만 알린다 */
  readonly #concurrentSeen = new Set<string>();
  #restored = false;
  #finish: (code: number) => void = () => {};
  readonly #mouseOn: boolean;
  readonly #copyOnSelect: boolean;
  /** 끌고 있는 중인 선택(칸 안에서 왼쪽 단추를 누른 채). 칸 경계를 넘지 않게 그 칸의 자리를 들고 있다 */
  #drag: { id: string; rect: { x: number; y: number } } | undefined;
  /** 글이 골라져 반전으로 그려지는 칸 */
  #selectedId: string | undefined;
  #lastPress: { slot: number; id: string; at: number } | undefined;
  readonly #truecolor: boolean;
  readonly #layoutStore: DeskLayoutStore | undefined;
  readonly #tabsStore: DeskTabsStore | undefined;
  /** 탭을 마지막으로 본 차례(가려진 탭의 해석기를 버릴 때 쓴다) */
  readonly #tabSeen = new Map<string, number>();
  #tabClock = 0;
  #shownTab = '';
  /** 탭 줄에서 누른 탭(놓을 때 옮기기나 이름 붙이기를 가린다) */
  #tabPress: { id: string; y: number; from: number; to: number; wasCurrent: boolean } | undefined;
  /** 끌고 있는 칸 사이의 선. 누른 때의 탭과 칸 수가 그대로일 때만 옮긴다 */
  #lineDrag: { tab: string; path: GridPath; layout: number; moved: boolean } | undefined;
  /** 쓰던 요청 글(#1380): 이름 → 글. 나중에 고친 것이 뒤에 온다 */
  readonly #drafts = new Map<string, string>();
  readonly #draftStore: DeskDraftStore | undefined;
  readonly #draftDebounceMs: number;
  readonly #draftMaxBytes: number;
  #draftTimer: NodeJS.Timeout | undefined;
  #draftDirty = false;
  #draftWarned = false;
  /** 칸 종류마다 지금 열린 입력이 어느 글에 붙었는가(붙을 때 한 번만 저장한 글로 채운다) */
  readonly #draftApplied = new Map<string, string>();
  readonly #commentStore: DeskCommentStore;
  readonly #noteOptions: DeskAppOptions['notes'];
  /** 메모 입력을 열 때마다 새로 만든다(시크릿 파일은 바뀔 수 있다) */
  #redact: NoteRedact | undefined;
  /** 이번 메모의 화면 글에서 버린 것 */
  #noteDropped: 'all' | 'some' | undefined;
  /** 이번 메모를 남기지 못하는 까닭 */
  #noteBlocked: string | undefined;
  /** 메모 입력을 연 때의 화면과 상태(#1982) */
  #noteCapture: Omit<NewDeskNote, 'text'> | undefined;
  /** 배치를 저장하지 못한 것을 이미 알렸다(같은 알림을 되풀이하지 않는다) */
  #layoutWarned = false;
  /** 나갈 때 배치를 저장하지 못했으면 화면을 되돌린 뒤 보일 글 */
  #exitWarning: string | undefined;
  /** 셸 칸(#873). 스튜디오·관문을 거치지 않는 로컬 셸이다. 칸을 비우면 끝난다 */
  readonly #shells = new Map<string, ShellEntry>();
  /** 해석이 밀려 잠시 멈춘 셸 칸 */
  readonly #paused = new Set<string>();
  readonly #execDir: string | undefined;
  readonly #shellTmp: string | undefined;
  #execServer: ExecServer | undefined;
  /** 열기 안내를 이미 냈다(desk를 띄운 동안 한 번) */
  #scriptNoticed = false;
  #shellSeq = 0;
  readonly #spawnShell: SpawnShell;
  readonly #keep: ShellKeep | undefined;
  readonly #catalog: SpriteCatalog | undefined;
  readonly #animate: boolean;
  /** 움짤 시계의 시작 */
  readonly #animStart = Date.now();
  #animTimer: NodeJS.Timeout | undefined;
  /** 밖 터미널 창이 포커스를 가졌다(1004로 받는다. 받지 못하면 늘 가진 것으로 본다) */
  #windowFocused = true;
  /** 앞글쇠 동안 입력 소스를 영문으로 바꾸는 설정이 켜졌다. 쓸 수 없으면 알리고 끈다 */
  #prefixAscii: boolean;
  readonly #openInputSources: (() => Promise<InputSources>) | undefined;
  #inputSource: PrefixInputSource | undefined;
  /** 읽지 못한 그림을 이미 알렸다 */
  readonly #spriteWarned = new Set<string>();
  readonly #shellEnv: Record<string, string | undefined>;
  readonly #shellCwd: string;
  readonly #firstShell: boolean;
  readonly #openHere: boolean;
  readonly #dockerReady: (() => Promise<boolean>) | undefined;
  readonly #repositoryNote: DeskAppOptions['repositoryNote'];
  readonly #settingsHost: SettingsHost | undefined;
  readonly #requirementsHost: RequirementsHost;
  /** 편집기를 띄운 동안(#894). 그사이 온 키는 편집기가 끝난 뒤의 desk로 가지 않게 버린다 */
  #editing = false;
  /** 칸에 처음 여는 중인 터미널. 끝나면 true(열림), false(열지 못함) */
  readonly #opening = new Map<string, Promise<boolean>>();
  /** AI 계정(#885). 계정에 고른 그림을 찾는 데 쓴다 */
  #accounts: DeskAccount[];
  /** 그림 폴더·계정 그림에서 단 카드 그림의 세션. 계정이 바뀌면 지우고 다시 단다 */
  readonly #assignedSprites = new Set<string>();
  #loginTimer: NodeJS.Timeout | undefined;
  #loginPolling = false;
  /** 휴대폰 짝 맺기 QR이 떠 있는 동안 기기가 더해졌는지 보는 시계 */
  #phoneTimer: NodeJS.Timeout | undefined;
  /** 여러 AI 비교를 다시 받는 시계(#892). 진행 중인 참가자가 있을 때만 건다 */
  #fleetTimer: NodeJS.Timeout | undefined;
  readonly #openUrl: ((url: string) => void) | undefined;
  /** 실행 화면(#895)이 받는 세션 이벤트 통로 */
  #runtimeStream: AbortController | undefined;
  /** 탐색형 QA가 도는 동안 상태를 다시 받는 시계(#916) */
  #qaTimer: ReturnType<typeof setTimeout> | undefined;
  #plansTimer: NodeJS.Timeout | undefined;
  /** 활동 기록을 받는 시계: 에이전트 안 화면이나 칸에 고정한 기록이 하나라도 있는 동안만 돈다(#1411) */
  #activityTimer: NodeJS.Timeout | undefined;
  /** 활동 기록을 받는 중인 세션 id(세션마다 겹친 요청을 막는다) */
  readonly #activityFetching = new Set<string>();
  /** 내용을 이미 물어본 권한: 세션 id → 권한 표시의 시각(ADR-386) */
  #permissionAsked: ReadonlyMap<string, string> = new Map();
  /** 지난번에 받기로 한 세션 id. 새로 들어온 세션은 바로 받는다 */
  #activityPolled = new Set<string>();
  /** 작업 나누기 화면의 계획을 받는 중(앞 요청이 끝나기 전에 또 받지 않는다) */
  #plansFetching = false;

  constructor(client: DeskClient, items: DeskState['items'], io: DeskIo, options: DeskAppOptions = {}) {
    this.#client = client;
    this.#io = io;
    this.#notify = options.notify !== false;
    this.#notifyDone = options.notifyDone !== false;
    this.#notifyInput = options.notifyInput !== false;
    this.#mouseOn = options.mouse !== false;
    this.#copyOnSelect = options.copyOnSelect !== false;
    this.#truecolor = options.truecolor !== false;
    this.#layoutStore = options.layoutStore;
    this.#tabsStore = options.tabsStore;
    this.#draftStore = options.draftStore;
    this.#draftDebounceMs = options.draftDebounceMs ?? 300;
    this.#draftMaxBytes = options.draftMaxBytes ?? MAX_DRAFT_BYTES;
    this.#commentStore = options.commentStore ?? memoryComments();
    this.#noteOptions = options.notes;
    this.#spawnShell = options.spawnShell ?? spawnWithNodePty;
    this.#keep = options.keep;
    this.#shellEnv = options.shellEnv ?? process.env;
    this.#shellCwd = options.shellCwd ?? process.cwd();
    this.#firstShell = options.firstShell === true;
    this.#openHere = options.openHere === true;
    this.#dockerReady = options.dockerReady;
    this.#repositoryNote = options.repositoryNote;
    this.#execDir = options.execDir;
    this.#shellTmp = options.shellTmp;
    this.#catalog = options.spriteCatalog;
    this.#animate = options.animate !== false;
    this.#settingsHost = options.settings;
    this.#prefixAscii = options.prefixAscii === true;
    this.#openInputSources = options.inputSources;
    this.#openUrl = options.openUrl;
    this.#requirementsHost = options.requirements ?? { editor: systemEditor(process.env) };
    this.#accounts = options.accounts ?? [];
    const prefix = options.prefix ? { prefixKey: options.prefix.key, prefixLabel: options.prefix.label } : {};
    const startMessage = [options.warnings?.length ? `설정: ${options.warnings.join(' / ')}` : '', options.updateNotice ?? ''].filter(Boolean).join(' / ');
    const warnings = startMessage ? { message: startMessage } : {};
    const theme = { name: options.theme ?? 'dark', depth: this.#truecolor ? 'truecolor' : '256' } as const;
    // 세션이 지워져 기록만 남은 레인·플릿 구성원은 열거나 고칠 수 없다: 처음부터 올리지 않는다(갱신도 #applyItems에서 같게 거른다)
    items = openableItems(items);
    const restored = this.#restored_(items);
    // 열린 칸이 없으면 스페이스 화면(카드)부터 보인다(#887)
    const open = (restored.state.slots ?? []).some((id, slot) => id && slot < (restored.state.layout ?? 1));
    const kitty = options.graphics === 'kitty' ? { kitty: new KittyImages() } : {};
    const ordered = byUrgency(items, new Set(restored.state.unseenDone ?? []));
    // 처음 고르는 세션은 끝난 지 오래되지 않은 것이다(#1980): 급한 순의 맨 앞이 석 달 전 실패면 첫 화면이 그 스페이스가 된다
    const kept = new Set([...(restored.state.flagged ?? []), ...(restored.state.unseenDone ?? [])]);
    const listed = deskSessions(ordered);
    let selected = Math.max(0, listed.findIndex((item) => !endedLongAgo(item, Date.now(), kept)));
    // 탭이 여럿이면 고른 탭의 고른 칸에서 시작한다(다른 스페이스를 고른 채 시작하지 않는다)
    if ((restored.state.tabs?.length ?? 0) > 1) {
      const space = restored.state.tabs!.find((tab) => tab.id === restored.state.tab)?.space;
      const inSlot = (id: string | undefined) => listed.findIndex((item) => item.id === id);
      // 고른 칸의 세션, 그 탭의 다른 칸, 그 스페이스의 첫 세션 차례다
      const found = [inSlot(restored.state.slots?.[restored.state.focus ?? 0]), ...(restored.state.slots ?? []).map(inSlot), listed.findIndex((item) => item.projectName === space && !endedLongAgo(item, Date.now(), kept))].find((at) => at >= 0);
      if (found !== undefined) selected = found;
    }
    this.#state = { ...initialState(), items: ordered, selected, ...(options.experimental === false ? { experimental: false } : {}), theme, sprites: options.sprites ?? {}, ...(options.firstShell ? { shellFirst: true } : {}), ...kitty, ...prefix, ...warnings, ...restored.state, ...(open ? {} : { view: 'space' as const }) };
    const features = options.settings?.features?.(options.experimental);
    if (features) this.#state = { ...this.#state, features: features.rows };
    if (restored.notices.length) this.#state = { ...this.#state, message: [this.#state.message, ...restored.notices].filter(Boolean).join(' / ') };
    this.#state = { ...this.#state, size: this.#size() };
    this.#shownTab = this.#state.tab;
    this.#tabSeen.set(this.#shownTab, ++this.#tabClock);
    // 지금 손에 든 탭이 기준이다. 없는 세션이라 비운 것은 이 desk가 바꾼 것으로 치지 않는다
    this.#tabsStore?.remember(this.#snapshot());
    this.#adoptShells();
    for (const item of items) this.#last.set(item.id, statusOf(item));
    if (this.#draftStore) {
      const loaded = this.#draftStore.load();
      for (const [key, text] of loaded.drafts) this.#drafts.set(key, text);
      if (loaded.warning) this.#state = { ...this.#state, message: [this.#state.message, loaded.warning].filter(Boolean).join(' / ') };
    }
  }

  /** 아래 줄에 한 줄을 알린다(밖에서 늦게 알게 된 것, 예: 새 판) */
  announce(message: string): void {
    this.#say(message);
  }

  /** 나갈 때 배치를 저장하지 못했으면 그 알림(desk가 화면을 되돌린 뒤 보인다) */
  get exitWarning(): string | undefined {
    return this.#exitWarning;
  }

  /** 저장해 둔 탭과 배치. 지금 없는 세션과 끝난 지 7일이 지난 세션(#1980)의 자리는 비운다 */
  #restored_(items: DeskState['items']): { state: Partial<DeskState>; notices: string[] } {
    const loaded = this.#tabsStore ? this.#tabsStore.load() : { layout: this.#layoutStore?.load(), notices: [] };
    const saved = loaded.layout;
    const sessions = deskSessions(items);
    const known = new Set(sessions.map((item) => item.id));
    // 표시해 둔 세션과 아직 안 본 세션의 칸은 오래됐어도 둔다
    const kept = new Set([...(saved?.flagged ?? []), ...(saved?.unseenDone ?? [])]);
    const now = Date.now();
    const old = new Set(sessions.filter((item) => endedLongAgo(item, now, kept)).map((item) => item.id));
    const clean = (slots: ReadonlyArray<string | undefined>, leaves: number, focus: number) => {
      const next = Array.from({ length: Math.max(SLOT_COUNT, leaves) }, (_, at) => {
        const id = slots[at];
        return id && at < leaves && known.has(id) && !old.has(id) ? id : undefined;
      });
      let chosen = Math.min(focus, leaves - 1);
      // 고른 칸을 비웠으면 남은 칸을 고른다(빈 칸을 고른 채로 시작하지 않는다)
      const emptied = slots[chosen];
      if (emptied && old.has(emptied)) chosen = Math.max(0, next.findIndex((id) => id !== undefined));
      return { slots: next, focus: chosen };
    };
    // 안 본 표시(#922)도 지금 있는 세션 것만 되살린다
    const flagged = saved?.flagged?.filter((id) => known.has(id));
    const unseenDone = saved?.unseenDone?.filter((id) => known.has(id));
    const marks = { ...(saved ? { sidebarHidden: saved.sidebarHidden } : {}), ...(flagged?.length ? { flagged } : {}), ...(unseenDone?.length ? { unseenDone } : {}) };
    if (loaded.tabs) {
      const { tabs, tab, lastTab } = loaded.tabs;
      const panes = tabs.map((entry) => ({ id: entry.id, panes: { grid: entry.grid, zoom: entry.zoom, ...clean(entry.slots, leafCount(entry.grid), entry.focus) } }));
      const current = panes.find((entry) => entry.id === tab)!.panes;
      return {
        notices: loaded.notices,
        state: {
          ...marks,
          tab,
          tabs: tabs.map(({ id, space, name }) => ({ id, space, ...(name ? { name } : {}) })),
          parked: panes.filter((entry) => entry.id !== tab),
          lastTab,
          grid: current.grid,
          layout: leafCount(current.grid),
          slots: current.slots,
          focus: current.focus,
          zoom: current.zoom,
        },
      };
    }
    // 탭 파일이 없다: 옛 배치 전체가 첫 탭이다. 스페이스는 고른 칸의 세션, 없으면 칸에 있는 첫 세션, 없으면 처음 고를 세션의 것이다
    const panes = saved ? clean(saved.slots, saved.layout, saved.focus) : undefined;
    const spaceOf = (id: string | undefined) => sessions.find((item) => item.id === id)?.projectName;
    const space =
      spaceOf(saved?.slots[saved.focus]) ??
      saved?.slots.map(spaceOf).find((name) => name !== undefined) ??
      deskSessions(byUrgency(items, new Set(unseenDone ?? []))).find((item) => !endedLongAgo(item, now, kept))?.projectName ??
      '';
    const id = newTabId();
    return {
      notices: loaded.notices,
      state: {
        ...marks,
        tab: id,
        tabs: [{ id, space }],
        lastTab: space ? [{ space, tab: id }] : [],
        ...(saved && panes ? { grid: PRESET_GRIDS[saved.layout], layout: saved.layout, slots: panes.slots, focus: panes.focus, zoom: saved.zoom } : {}),
      },
    };
  }

  /** 저장할 것: 모든 탭. 셸 칸과 활동 기록 칸은 빈 칸으로 적는다 */
  #snapshot(): TabsSnapshot {
    const state = this.#state;
    const tabs: SavedTab[] = allPanes(state).map(({ tab, panes }) => ({
      ...tab,
      grid: panes.grid,
      // 셸 칸은 남기지 않는다: 도는 셸의 자리는 셸을 든 프로세스가 안다. 파일에 적으면 셸이 없어진 뒤에 이어진 것처럼 보인다
      slots: Array.from({ length: leafCount(panes.grid) }, (_, at) => (isShellId(panes.slots[at]) || isPinId(panes.slots[at]) ? undefined : panes.slots[at])),
      focus: panes.focus,
      zoom: panes.zoom,
    }));
    const space = currentTab(state).space;
    return {
      tabs,
      tab: state.tab,
      lastTab: [...state.lastTab.filter((entry) => entry.space !== space), ...(space ? [{ space, tab: state.tab }] : [])],
      sidebarHidden: state.sidebarHidden === true,
      // 안 본 표시(#922)는 다시 열어도 남는다
      flagged: state.flagged ?? [],
      unseenDone: state.unseenDone ?? [],
    };
  }

  #saveLayout(): void {
    this.#tellPlaces();
    if (!this.#tabsStore && !this.#layoutStore) return;
    try {
      if (this.#tabsStore) this.#tabsStore.save(this.#snapshot());
      else {
        const snapshot = this.#snapshot();
        const current = snapshot.tabs.find((tab) => tab.id === snapshot.tab)!;
        this.#layoutStore!.save({ ...mirrorOf(current), sidebarHidden: snapshot.sidebarHidden, flagged: snapshot.flagged, unseenDone: snapshot.unseenDone });
      }
    } catch (error) {
      const text = `칸 배치를 저장하지 못했습니다: ${messageOf(error)}`;
      if (this.#restored) {
        if (!this.#layoutWarned) this.#exitWarning = text;
      } else if (!this.#layoutWarned) this.#say(text);
      this.#layoutWarned = true;
    }
  }

  /** 지금 상태(테스트가 본다) */
  get state(): DeskState {
    return this.#state;
  }

  run(): Promise<number> {
    const done = new Promise<number>((resolve) => {
      this.#finish = resolve;
    });
    this.#io.guard?.(
      () => this.#restore(),
      (code) => this.#stop(code),
    );
    this.#io.write(ENTER_SCREEN + (this.#mouseOn ? MOUSE_ON : '') + (this.#animate ? FOCUS_ON : ''));
    this.#io.setRaw(true);
    this.#io.onInput((chunk) => this.#onInput(chunk));
    this.#io.onResize(() => {
      // 칸 해석기와 화면은 바로 맞추고, 스튜디오에는 크기가 멈춘 뒤 한 번만 알린다
      this.#prevFrame = [];
      this.#state = { ...this.#state, size: this.#size() };
      this.#ensurePanes();
      this.#render();
      clearTimeout(this.#resizeTimer);
      this.#resizeTimer = setTimeout(() => this.#syncPanes(), RESIZE_SETTLE_MS);
    });
    if (this.#prefixAscii) void this.#startInputSource();
    this.#pollTimer = setInterval(() => void this.#poll(), POLL_MS);
    this.#clockTimer = setInterval(() => this.#scheduleRender(), CLOCK_MS);
    this.#openAgentsStream();
    this.#startExecServer();
    // 사용량(#889): 처음 한 번, 그 뒤 1분마다
    void this.#fetchUsage({ refresh: false, force: true });
    if (this.#client.limits) this.#usageTimer = setInterval(() => void this.#fetchUsage({ refresh: false, force: true }), USAGE_POLL_MS);
    // 되살린 배치의 칸을 연다
    if (this.#visible().length > 0) this.#slotsChanged();
    else if (this.#firstShell) this.#openFirstShell();
    this.#render();
    return done;
  }

  /** 켜자마자 보이는 셸 칸. 아래 줄은 셸 설명 대신 시작 알림(설정 오류·새 판)이나 기다리는 세션을 보이고, 없으면 키 안내를 보인다 */
  #openFirstShell(): void {
    const started = this.#state.message;
    this.#state = { ...this.#state, view: undefined };
    void this.#openShell(this.#state.focus, this.#state.tab, true);
    const waiting = needsYou(this.#state, Date.now()).length;
    const message = [started, waiting ? `확인할 세션 ${waiting}개 · ${this.#state.prefixLabel ?? 'Ctrl-b'} j로 봅니다` : ''].filter(Boolean).join(' / ');
    this.#state = { ...this.#state, message: message || undefined };
  }

  /** jangseung exec가 붙는 소켓을 연다. 못 열어도 desk는 그대로 돈다(exec만 안 된다) */
  #startExecServer(): void {
    if (!this.#execDir) return;
    const host: ExecHost = {
      list: () => this.#execList(),
      exec: (pane, request) => this.#execRun(pane, request),
    };
    const server = new ExecServer(host);
    this.#execServer = server;
    void server.listen(this.#execDir).then((ok) => {
      if (!ok || this.#restored) {
        server.close();
        if (this.#execServer === server) this.#execServer = undefined;
      }
    });
  }

  #execList(): ShellInfo[] {
    const tabs = allPanes(this.#state);
    const tabOf = (id: string): Pick<ShellInfo, 'tab'> => {
      const found = tabs.find((entry) => entry.panes.slots.includes(id));
      if (!found) return {};
      const { tab } = found;
      const number = spaceTabs(this.#state, tab.space).findIndex((entry) => entry.id === tab.id) + 1;
      return { tab: { number, ...(tab.name ? { name: tab.name } : {}), ...(tab.space ? { space: tab.space } : {}) } };
    };
    return [...this.#shells.entries()].map(([id, shell]) => ({
      ...tabOf(id),
      id,
      dir: shell.dir,
      open: shell.scriptOpen === true && !shell.ended,
      state: shell.ended ? 'ended' : !shell.exec ? 'no-integration' : shell.exec.phase === 'input' ? 'ready' : shell.exec.phase === 'unknown' ? 'no-integration' : 'busy',
    }));
  }

  /**
   * 칸 id가 desk가 든 셸 칸 표(#shells)에 있고 아직 살아 있을 때만 그 셸에 넣는다. 표에는 desk가 직접 띄운 셸 칸만 있다 —
   * 에이전트 세션의 터미널은 스튜디오가 들고 있어 이 표에 없으므로 어떤 id를 줘도 닿지 않는다
   */
  async #execRun(pane: string, request: ExecRequest) {
    if (this.#restored) return { status: 'not-shell' as const, message: 'desk가 끝나는 중입니다' };
    const shell = this.#shells.get(pane);
    if (!shell) return { status: 'not-shell' as const, message: `${pane}은(는) desk의 셸 칸이 아닙니다. 에이전트 세션 칸에는 명령을 넣지 않습니다` };
    if (shell.ended || !shell.pty) return { status: 'not-shell' as const, message: '그 셸은 끝났거나 아직 뜨지 않았습니다' };
    if (shell.scriptOpen !== true) return { status: 'refused' as const, reason: 'closed' as const, message: `${pane} 칸은 스크립트에 열려 있지 않습니다. 사람이 desk에서 그 칸을 골라 Ctrl-b k로 열어야 합니다. 아무것도 넣지 않았습니다` };
    if (!shell.exec) return { status: 'refused' as const, reason: 'no-integration' as const, message: '이 셸 칸은 셸 통합이 없는 셸입니다(지원: zsh, bash 4.4 이상). 아무것도 넣지 않았습니다' };
    this.#used(pane);
    return shell.exec.run(request);
  }

  #size(): { cols: number; rows: number } {
    const { cols, rows } = this.#io.size();
    return { cols: Math.max(20, cols), rows: Math.max(6, rows) };
  }

  #onInput(raw: string): void {
    // 편집기를 띄우는 동안 온 글자는 desk의 키가 아니다(#894)
    if (this.#editing) return;
    let chunk = raw;
    if (this.#animate) {
      // 창 포커스 알림은 키가 아니다. 움짤을 멈추거나 다시 움직이는 데만 쓴다
      chunk = raw.replace(FOCUS_EVENT, (_, which: string) => {
        this.#windowFocused = which === 'I';
        return '';
      });
      if (chunk !== raw) this.#scheduleRender();
      if (!chunk) return;
    }
    clearTimeout(this.#pendingTimer);
    this.#lastKeyAt = Date.now();
    // 놓음을 받지 못한 선 끌기는 키가 오면 끝낸다(크기 알림이 미뤄진 채 남지 않게)
    if (this.#lineDrag && !chunk.startsWith('\x1b[<')) this.#endLineDrag();
    this.#take(handleInput({ ...this.#state, size: this.#size() }, chunk));
    // 조각 끝에서 끊긴 이스케이프 열은 잠깐 기다린다. 이어지는 조각이 없으면 그대로 처리한다(혼자 누른 Esc)
    if (this.#state.pending) this.#pendingTimer = setTimeout(() => this.#take(flushPending(this.#state)), ESC_WAIT_MS);
  }

  #take({ state, effects }: { state: DeskState; effects: Effect[] }): void {
    this.#state = state;
    for (const effect of effects) this.#apply(effect);
    // 마우스로 사이드바를 고르는 중이 되기도 해서 할 일을 한 뒤의 상태를 본다
    this.#syncInputSource();
    this.#clampRecords();
    this.#clampHelp();
    this.#clearSeen();
    this.#scheduleRender();
  }

  /** 입력 소스를 바꿀 준비를 한다. 쓸 수 없으면 한 번 알리고 끈다 */
  async #startInputSource(): Promise<void> {
    if (!this.#openInputSources || this.#inputSource) return;
    try {
      const sources = await this.#openInputSources();
      if (this.#prefixAscii && !this.#restored) this.#inputSource ??= new PrefixInputSource(sources);
    } catch (error) {
      this.#dropInputSource(error);
    }
  }

  #stopInputSource(): void {
    try {
      this.#inputSource?.release();
      this.#inputSource = undefined;
    } catch (error) {
      this.#dropInputSource(error);
    }
  }

  #syncInputSource(): void {
    try {
      this.#inputSource?.sync(this.#state.prefix || this.#state.heldPrefix === true);
    } catch (error) {
      this.#dropInputSource(error);
    }
  }

  /** 입력 소스를 다루지 못했다: 까닭을 알리고 이 desk에서는 더 쓰지 않는다. 설정 파일은 그대로 둔다 */
  #dropInputSource(error: unknown): void {
    this.#inputSource = undefined;
    this.#prefixAscii = false;
    const text = `앞글쇠 동안 영문으로 바꾸기를 껐습니다: ${messageOf(error)}`;
    if (this.#restored) this.#exitWarning = text;
    else if (this.#state.settings) this.#patchSettings((settings) => ({ ...settings, note: text }));
    else this.#say([this.#state.message, text].filter(Boolean).join(' / '));
  }

  /** 도움말을 끝보다 더 굴리지 않는다(#945). 끝에서 더 내린 만큼 다시 올려야 하는 일이 없게 */
  #clampHelp(): void {
    const offset = this.#state.helpOffset;
    if (!this.#state.help || offset === undefined) return;
    const max = helpMaxOffset(this.#size(), this.#state.helpText);
    if (offset > max) this.#state = { ...this.#state, helpOffset: max };
  }

  /** 기록 화면을 끝보다 더 굴리지 않는다(끝에서 더 내린 만큼 다시 올려야 하는 일이 없게) */
  #clampRecords(): void {
    const records = this.#state.records;
    if (!records) return;
    const size = this.#size();
    const limit = recordsScrollLimit(records, { theme: this.#state.theme ?? DEFAULT_THEME, width: size.cols, height: size.rows - 2, now: Date.now() });
    if (records.scroll > limit) this.#state = { ...this.#state, records: { ...records, scroll: limit } };
  }

  /** 지금 고른 칸의 세션 */
  #focused(): string | undefined {
    return this.#state.focus < this.#state.layout ? this.#state.slots[this.#state.focus] : undefined;
  }

  /**
   * 사람이 본 세션의 표시를 지운다: 고른 칸의 세션, 사이드바를 고르는 중이면 고른 세션.
   * 안 본 끝남(#922)은 다시 일을 시작했거나 사라진 세션 것도 지운다. 바뀌었으면 배치와 함께 저장한다
   */
  #clearSeen(): void {
    const seen = new Set<string>();
    const focused = this.#state.view === undefined ? this.#focused() : undefined;
    if (focused) seen.add(focused);
    if (this.#state.browsing) {
      const selected = deskSessions(this.#state.items)[this.#state.selected]?.id;
      if (selected) seen.add(selected);
    }
    for (const id of seen) this.#bells.delete(id);
    let changed = false;
    const flagged = this.#state.flagged?.filter((id) => !seen.has(id));
    if (flagged && flagged.length !== this.#state.flagged!.length) {
      this.#state = { ...this.#state, flagged };
      changed = true;
    }
    const byId = new Map(this.#state.items.map((item) => [item.id, item]));
    const unseenDone = this.#state.unseenDone?.filter((id) => {
      const item = byId.get(id);
      return !seen.has(id) && item !== undefined && urgencyRank(item, false) === 0;
    });
    if (unseenDone && unseenDone.length !== this.#state.unseenDone!.length) {
      this.#state = { ...this.#state, unseenDone };
      changed = true;
    }
    if (changed) this.#saveLayout();
  }

  /** 사람이 지금 이 세션을 보고 있다(#922): 칸 화면의 고른 칸이고, 덮는 화면이 없고, 밖 터미널 창이 포커스를 가졌다 */
  #seeing(id: string): boolean {
    const state = this.#state;
    if (state.view !== undefined || this.#focused() !== id || !this.#windowFocused) return false;
    return !(state.tabName || state.help || state.settings || state.records || state.detail || state.requirements || state.runtime || state.fleets || state.plans || state.folder || state.switcher || state.tree || state.inside);
  }

  /** 메모를 열 때의 화면과 상태를 가려서 떠 둔다(#1982). 적는 동안 화면이 바뀌어도 본 것이 남는다 */
  #captureNote(): void {
    this.#noteCapture = undefined;
    const notes = this.#noteOptions;
    this.#noteBlocked = undefined;
    this.#redact = undefined;
    if (!notes) return;
    let redact: NoteRedact;
    try {
      redact = createNoteRedactor(notes.env ?? process.env, { ...(notes.appRoot ? { appRoot: notes.appRoot } : {}) });
    } catch (error) {
      // 가릴 값을 다 알지 못하면 아무것도 뜨지 않는다
      this.#noteBlocked = messageOf(error);
      this.#say(`이 메모는 저장하지 않습니다: ${this.#noteBlocked}`);
      return;
    }
    this.#redact = redact;
    const size = this.#io.size();
    const state = this.#state;
    let screenText: string[];
    const report: { dropped?: 'all' | 'some' } = {};
    try {
      screenText = captureScreenText(state, this.#size(), this.#paneCaptures(), redact, report);
    } catch (error) {
      screenText = [`[화면 글을 뜨지 못했습니다: ${cleanField(redact, messageOf(error))}]`];
    }
    const session = noteSession(state, redact);
    this.#noteDropped = report.dropped;
    this.#noteCapture = {
      version: 1,
      createdAt: new Date().toISOString(),
      jangseung: notes.version ?? '모름',
      terminal: { cols: size.cols, rows: size.rows },
      screen: screenKind(state),
      ...(session ? { session } : {}),
      screenText,
    };
  }

  #saveNote(text: string): void {
    const capture = this.#noteCapture;
    this.#noteCapture = undefined;
    if (!this.#noteOptions || !this.#redact || !capture) {
      this.#say(this.#noteBlocked ? `메모를 남기지 않았습니다: ${this.#noteBlocked}` : '메모를 남길 곳이 없습니다');
      return;
    }
    try {
      const id = this.#noteOptions.store.save({ ...capture, text: cleanNoteText(this.#redact, text) });
      const dropped = this.#noteDropped ? ` · 화면 글${this.#noteDropped === 'some' ? ' 일부' : '은'} 빠짐(비밀값 의심)` : '';
      this.#say(`메모를 남겼습니다(${id})${dropped} · 목록은 jangseung notes`);
    } catch (error) {
      this.#say(`메모를 남기지 못했습니다: ${messageOf(error)}`);
    }
  }

  /** 칸마다의 가리기 전 글. 그리는 자리(#render)와 같은 제목과 알림을 쓴다 */
  #paneCaptures(): PaneCapture[] {
    const placed = placePanes(this.#size().cols, this.#size().rows, this.#state).panes;
    return this.#state.slots.map((id, slot) => {
      const rect = placed.find((entry) => entry.slot === slot)?.rect;
      const fallback = rect ? terminalSize(rect) : { cols: 80, rows: 24 };
      if (!id) return { ...fallback };
      // 활동 기록 칸은 상태의 글로 그린다(가린 상태를 받는다)
      if (isPinId(id)) return { ...fallback, text: renderPin(this.#state, id, fallback), title: pinTitle(this.#state, id) };
      const pane = this.#panes.get(id);
      const note = this.#notes.get(id);
      const shell = isShellId(id) ? this.#shells.get(id) : undefined;
      // 폴더 이름만 떼기 전에 가린다(홈 폴더면 사용자 이름이 남는다)
      const dir = shell ? (this.#redact?.(shell.dir) ?? '') : '';
      return {
        ...(pane ? { text: pane.textToViewportEnd(), cols: pane.viewCols, rows: pane.rows } : fallback),
        ...(shell ? { title: `셸 · 검증 밖${shell.scriptOpen ? ' · 스크립트에 열림' : ''} · ${basename(dir) || dir}` } : {}),
        ...(note ? { note } : {}),
      };
    });
  }

  #send(id: string, data: string): void {
    // 활동 기록 칸은 터미널이 아니다. 키 처리 쪽이 이미 거르지만, 보내는 자리 한 곳에서도 막는다
    if (isPinId(id)) return;
    if (isShellId(id)) {
      const shell = this.#shells.get(id);
      if (shell?.pty && !shell.ended) shell.pty.write(data);
      return;
    }
    this.#client.input(id, data).catch((error: unknown) => this.#say(`입력을 보내지 못했습니다: ${messageOf(error)}`));
  }

  /** 글쇠가 간 셸은 다른 것으로 바꾸지 않는다 */
  #used(id: string): void {
    if (this.#state.freshShells?.includes(id)) this.#state = { ...this.#state, freshShells: this.#state.freshShells.filter((shell) => shell !== id) };
  }

  #apply(effect: Effect): void {
    switch (effect.type) {
      case 'input': {
        this.#clearSelection();
        this.#used(effect.id);
        // 안쪽 CLI가 응용 커서 키 모드면 방향키를 그 꼴로 바꾼다(밖 터미널은 늘 보통 꼴로 보낸다)
        const modes = this.#panes.get(effect.id)?.modes();
        this.#send(effect.id, modes ? toInnerKeys(effect.data, modes) : effect.data);
        return;
      }
      case 'paste':
        this.#clearSelection();
        this.#used(effect.id);
        this.#send(effect.id, pasteFor(effect, this.#panes.get(effect.id)?.modes().bracketedPaste ?? false));
        return;
      case 'reopen':
        // 끝났거나 열지 못한 터미널만 다시 연다. 열려 있으면 크기가 같아 아무것도 보내지 않는다
        if (this.#closed.delete(effect.id)) {
          this.#sizes.delete(effect.id);
          this.#renewStream(effect.id);
        }
        this.#syncPanes();
        return;
      case 'close':
        if (isShellId(effect.id)) {
          this.#closeShell(effect.id, effect.confirmed === true);
          return;
        }
        this.#slotsChanged();
        this.#saveLayout();
        return;
      case 'open':
      case 'layout':
        this.#slotsChanged();
        this.#saveLayout();
        return;
      case 'resize':
        // 해석기는 바로 맞추고, 스튜디오에는 크기가 멈춘 뒤 알린다
        this.#prevFrame = [];
        clearTimeout(this.#resizeTimer);
        if (effect.done) {
          this.#syncPanes();
          this.#saveLayout();
        } else {
          this.#ensurePanes();
          this.#resizeTimer = setTimeout(() => this.#syncPanes(), RESIZE_SETTLE_MS);
        }
        return;
      case 'tab-close':
        this.#closeTab(effect.id, effect.confirmed === true);
        return;
      case 'note-open':
        this.#captureNote();
        return;
      case 'note-save':
        this.#saveNote(effect.text);
        return;
      case 'usage':
        void this.#fetchUsage({ refresh: effect.refresh, force: effect.refresh });
        return;
      case 'mouse':
        this.#mouse(effect);
        return;
      case 'copy':
        this.#copy(effect.id, effect.action, effect.text);
        return;
      case 'quit': {
        // desk가 직접 든 셸은 함께 끝난다. 그런 셸이 살아 있으면 한 번 묻는다
        const live = [...this.#shells.values()].filter((shell) => shell.own && !shell.ended).length;
        if (live > 0 && !effect.confirmed) {
          this.#state = { ...this.#state, confirm: { action: 'quit', id: '', title: `셸 칸 ${live}개` } };
          return;
        }
        this.#stop(0);
        return;
      }
      case 'shell':
        void this.#openShell(effect.slot, effect.tab, effect.auto);
        return;
      case 'scriptOpen': {
        const shell = this.#shells.get(effect.id);
        // 순번이 아니라 id로 본다: 같은 입력 조각의 뒤 키가 칸을 나누면 순번이 밀린다
        if (!shell || shell.ended || !this.#state.slots.includes(effect.id)) return;
        shell.scriptOpen = !shell.scriptOpen;
        if (!shell.scriptOpen) this.#say('이 셸 칸을 스크립트에서 닫았습니다');
        else if (!this.#scriptNoticed) {
          this.#scriptNoticed = true;
          this.#say('이 셸 칸을 스크립트에 열었습니다. 열어 둔 칸은 같은 사용자의 어느 프로세스든(이 컴퓨터 방식 세션의 에이전트 포함) jangseung exec로 명령을 넣을 수 있습니다. 다시 Ctrl-b k로 닫습니다');
        } else this.#say('이 셸 칸을 스크립트에 열었습니다(다시 Ctrl-b k로 닫습니다)');
        this.#prevFrame = [];
        this.#scheduleRender();
        return;
      }
      case 'prompt':
        void this.#openPrompt();
        return;
      case 'preview':
        this.#schedulePreview(effect.text);
        return;
      case 'submit':
        void this.#submit(effect.projectId, effect.request, effect.choice, effect.allowCheckChanges === true);
        return;
      case 'session':
        void this.#sessionAction(effect.action, effect.id);
        return;
      case 'rename':
        void this.#rename(effect.id, effect.label);
        return;
      case 'settings-open':
        this.#openSettings();
        return;
      case 'settings':
        void this.#settingsEffect(effect.effect);
        return;
      case 'plans-open':
        this.#openPlans();
        return;
      case 'plans':
        void this.#plansEffect(effect.effect);
        return;
      case 'requirements-open':
        this.#openRequirements(effect.id, effect.title);
        return;
      case 'requirements':
        if (effect.effect.type !== 'close') void this.#requirementsEffect(effect.effect);
        return;
      case 'records':
        if (effect.open) void this.#openRecords();
        if (effect.load) void this.#loadRecords(effect.load);
        return;
      case 'detail':
        void this.#detailAction(effect.action);
        return;
      case 'fleets-open':
        this.#openFleets();
        return;
      case 'fleets':
        void this.#fleetsEffect(effect.effect);
        return;
      case 'runtime-open':
        this.#openRuntime(effect.id);
        return;
      case 'runtime':
        void this.#runtimeEffect(effect.effect);
        return;
      case 'folder':
        void this.#folderEffect(effect.effect);
        return;
      case 'project-remove':
        void this.#removeProject(effect.id, effect.name);
        return;
      case 'changes-open':
        this.#openChanges(effect.id, effect.title);
        return;
      case 'changes':
        void this.#changesEffect(effect.effect);
        return;
      case 'inside-open':
        this.#syncActivity(effect.id);
        return;
    }
  }

  // ─── 활동 기록 받기(#1411) ───

  /** 활동 기록이 필요한 세션: 에이전트 안 화면이 보는 세션과, 보이는 칸에 기록을 고정한 세션 */
  #wantedActivity(): Set<string> {
    const wanted = new Set<string>();
    if (this.#state.inside) wanted.add(this.#state.inside.id);
    this.#state.slots.forEach((id, slot) => {
      const pin = slot < this.#state.layout && isPinId(id) ? this.#state.pins?.[id] : undefined;
      if (pin) wanted.add(pin.session);
    });
    return wanted;
  }

  /**
   * 활동 기록 받기를 한 군데로 모은다: 세션마다 요청 하나를 INSIDE_POLL_MS마다 보내고, 받은 것을 그 세션을 보는 모든 곳(에이전트 안 화면, 고정한 칸들)에 나눠 준다.
   * 필요한 세션이 없으면 시계를 끈다. force는 이미 받던 세션이어도 지금 한 번 받는다(에이전트 안 화면을 다시 열었을 때)
   */
  #syncActivity(force?: string): void {
    const wanted = this.#wantedActivity();
    if (wanted.size === 0) {
      clearInterval(this.#activityTimer);
      this.#activityTimer = undefined;
      this.#activityPolled = wanted;
      return;
    }
    if (!this.#client.agentActivity) {
      const failure = { status: 404, message: '이 스튜디오는 활동 기록을 지원하지 않습니다' };
      for (const id of wanted) this.#patchActivity(id, (inside) => insideFailed(inside, failure), (pin) => pinFailed(pin, { ...failure, old: true }));
      this.#activityPolled = wanted;
      return;
    }
    if (!this.#activityTimer) {
      this.#activityTimer = setInterval(() => this.#activityTick(), INSIDE_POLL_MS);
      this.#activityTimer.unref?.();
    }
    for (const id of wanted) if (force === id || !this.#activityPolled.has(id)) void this.#loadActivity(id);
    this.#activityPolled = wanted;
  }

  #activityTick(): void {
    const wanted = this.#wantedActivity();
    this.#activityPolled = wanted;
    if (wanted.size === 0) {
      clearInterval(this.#activityTimer);
      this.#activityTimer = undefined;
      return;
    }
    for (const id of wanted) void this.#loadActivity(id);
  }

  /** 받은 것(또는 실패)을 그 세션을 보는 에이전트 안 화면과 고정한 칸들에 넣는다 */
  #patchActivity(id: string, inside: (state: InsideState) => InsideState, pin: (state: PinState) => PinState): void {
    let state = this.#state;
    let changed = false;
    if (state.inside?.id === id) {
      state = { ...state, inside: inside(state.inside) };
      changed = true;
    }
    if (state.pins) {
      const pins = { ...state.pins };
      for (const [key, entry] of Object.entries(pins)) {
        if (entry.session !== id) continue;
        pins[key] = pin(entry);
        changed = true;
      }
      state = { ...state, pins };
    }
    if (!changed) return;
    this.#state = state;
    this.#scheduleRender();
  }

  async #loadActivity(id: string): Promise<void> {
    const load = this.#client.agentActivity;
    if (!load || this.#activityFetching.has(id)) return;
    this.#activityFetching.add(id);
    try {
      const data = await load.call(this.#client, id);
      if (this.#restored) return;
      this.#patchActivity(id, (current) => insideLoaded(current, data), (current) => pinLoaded(current, data));
    } catch (error) {
      if (this.#restored) return;
      const status = error instanceof StudioRequestError ? error.status : undefined;
      const failure = { ...(status !== undefined ? { status } : {}), message: messageOf(error) };
      this.#patchActivity(id, (current) => insideFailed(current, failure), (current) => pinFailed(current, failure));
    } finally {
      this.#activityFetching.delete(id);
    }
  }

  // ─── 지금 변경(#924) ───

  #openChanges(id: string, title: string): void {
    let comments: DeskComment[] = [];
    try {
      comments = this.#commentStore.load(id);
    } catch {
      // 읽지 못한 의견은 없는 것으로 연다(화면은 변경을 먼저 보인다)
    }
    const opened = openChanges(id, title, comments);
    this.#state = { ...this.#state, changes: opened.state };
    for (const effect of opened.effects) void this.#changesEffect(effect);
  }

  #patchChanges(id: string, change: (state: ChangesState) => ChangesState): void {
    const changes = this.#state.changes;
    if (!changes || changes.id !== id) return;
    this.#state = { ...this.#state, changes: change(changes) };
    this.#scheduleRender();
  }

  async #changesEffect(effect: ChangesEffect): Promise<void> {
    switch (effect.type) {
      case 'close':
        return;
      case 'load':
        try {
          const data = await this.#call('liveChanges')(effect.id);
          this.#patchChanges(effect.id, (state) => changesLoaded(state, data));
        } catch (error) {
          this.#patchChanges(effect.id, (state) => changesFailed(state, messageOf(error)));
        }
        return;
      case 'save-comments':
        try {
          const note = this.#commentStore.save(effect.id, effect.comments);
          if (note) this.#patchChanges(effect.id, (state) => ({ ...state, note }));
        } catch (error) {
          this.#patchChanges(effect.id, (state) => ({ ...state, note: `의견을 저장하지 못했습니다: ${messageOf(error)}` }));
        }
        return;
      case 'send':
        await this.#work(effect.id, effect.text, {
          done: `의견 ${effect.count}개를 칸에 넣었습니다. 살펴보고 Enter로 보냅니다(보낸 의견은 x로 해결 표시할 때까지 다음 묶음에도 들어갑니다)`,
          blocked: (text) => this.#patchChanges(effect.id, (state) => ({ ...state, note: text })),
        });
        return;
    }
  }

  // ─── 폴더 열기(#916) ───

  #patchFolder(change: (folder: FolderState) => FolderState): void {
    const folder = this.#state.folder;
    if (!folder) return;
    this.#state = { ...this.#state, folder: change(folder) };
    this.#scheduleRender();
  }

  async #folderEffect(effect: FolderEffect): Promise<void> {
    switch (effect.type) {
      case 'close':
        return;
      case 'skip':
        return this.#openPrompt(undefined, undefined, false);
      case 'list':
        try {
          const listing = await this.#call('folders')(effect.path);
          this.#patchFolder((folder) => applyListing(folder, effect.path, listing));
        } catch (error) {
          this.#patchFolder((folder) => listingFailed(folder, effect.path, messageOf(error)));
        }
        return;
      case 'propose':
        try {
          const proposal = await this.#call('proposeFolder')(effect.path);
          this.#patchFolder((folder) => ({ ...folder, sending: false, proposal, repositoryNote: undefined }));
          const note = await this.#repositoryNote?.(proposal.detection.folder, proposal.detection.hasSpec);
          // 살피는 동안 다른 폴더로 갔으면 붙이지 않는다
          if (note) this.#patchFolder((folder) => (folder.proposal === proposal ? { ...folder, repositoryNote: note } : folder));
        } catch (error) {
          this.#patchFolder((folder) => ({ ...folder, sending: false, error: `이 폴더를 열 수 없습니다: ${messageOf(error)}` }));
        }
        return;
      case 'register': {
        if (effect.relink) return this.#relinkProject(effect.relink, effect.path, effect.workspace);
        try {
          const result = await this.#call('registerFolder')(effect.path, effect.workspace);
          const name = this.#state.folder?.proposal?.detection.name ?? result.id;
          this.#state = { ...this.#state, folder: undefined };
          // 등록한 프로젝트로 바로 새 요청을 연다. 스페이스는 세션이 생기면 사이드바에 나온다
          await this.#openPrompt(result.id, `‹${name}›을 ${result.created ? '프로젝트로 등록했습니다' : '엽니다(이미 등록한 폴더)'}${result.written.length ? ` · 만든 파일 ${result.written.join(', ')}` : ''}. 첫 요청을 쓰세요`);
        } catch (error) {
          this.#patchFolder((folder) => ({ ...folder, sending: false, proposal: undefined, error: `등록하지 못했습니다: ${messageOf(error)}` }));
        }
        return;
      }
    }
  }

  /** 등록에서 뺀 뒤 남은 목록으로 새 요청을 다시 연다. 거절되면 까닭만 알린다 */
  async #removeProject(id: string, name: string): Promise<void> {
    try {
      await this.#call('removeProject')(id);
      await this.#openPrompt(undefined, `‹${name}›을 목록에서 뺐습니다(폴더 안의 파일과 세션 기록은 남습니다)`);
    } catch (error) {
      this.#say(`‹${name}›을 빼지 못했습니다: ${messageOf(error)}`);
    }
  }

  async #relinkProject(target: { id: string; name: string }, folder: string, workspace?: { test: readonly string[] }): Promise<void> {
    try {
      const result = await this.#call('relinkProject')(target.id, folder, workspace);
      this.#state = { ...this.#state, folder: undefined };
      await this.#openPrompt(result.id, `‹${target.name}›을 ${result.path}에 다시 이었습니다${result.written.length ? ` · 만든 파일 ${result.written.join(', ')}` : ''}`);
    } catch (error) {
      this.#patchFolder((state) => ({ ...state, sending: false, proposal: undefined, error: `다시 잇지 못했습니다: ${messageOf(error)}` }));
    }
  }

  // ─── 실행·미리보기·저장소 화면(#895) ───

  /** 실행 화면을 바꾼다. 그사이 닫혔거나 다른 세션의 화면이면 아무것도 하지 않는다 */
  #patchRuntime(id: string, change: (runtime: NonNullable<DeskState['runtime']>) => NonNullable<DeskState['runtime']>): void {
    const runtime = this.#state.runtime;
    if (!runtime || runtime.id !== id) return;
    this.#state = { ...this.#state, runtime: change(runtime) };
    this.#scheduleRender();
  }

  #closeRuntimeStream(): void {
    this.#runtimeStream?.abort();
    this.#runtimeStream = undefined;
    clearTimeout(this.#qaTimer);
    this.#qaTimer = undefined;
  }

  /** 키 처리가 연 실행 화면에 그 세션의 이벤트를 흘린다. 닫으면(close) 통로를 끊는다. 옛 스튜디오면 화면에 까닭을 보인다 */
  #openRuntime(id: string): void {
    this.#closeRuntimeStream();
    if (!this.#client.sessionEvents) {
      this.#state = { ...this.#state, runtime: undefined };
      this.#say('이 스튜디오는 실행 화면을 지원하지 않습니다. 스튜디오를 새로 띄운 뒤 다시 엽니다');
      return;
    }
    this.#state = { ...this.#state, help: false, message: undefined };
    const controller = new AbortController();
    this.#runtimeStream = controller;
    this.#call('sessionEvents')(
      id,
      (event) => {
        if (controller.signal.aborted) return;
        this.#patchRuntime(id, (runtime) => applyRuntimeEvent(runtime, event));
      },
      controller.signal,
    ).then(
      () => {
        if (!controller.signal.aborted) this.#patchRuntime(id, (runtime) => ({ ...runtime, error: '스튜디오가 세션 이벤트를 끊었습니다. Esc로 닫고 다시 여세요' }));
      },
      (error: unknown) => {
        if (!controller.signal.aborted) this.#patchRuntime(id, (runtime) => ({ ...runtime, error: `세션 이벤트를 받지 못했습니다: ${messageOf(error)}` }));
      },
    );
  }

  /** 탐색형 QA의 마지막 실행을 받는다. 도는 중이면 조금 뒤 다시 받는다(웹 화면과 같은 1.2초) */
  async #loadQa(id: string): Promise<void> {
    try {
      const run = await this.#call('exploreQa')(id);
      this.#patchRuntime(id, (runtime) => ({ ...runtime, qa: { ...runtime.qa, run, loading: false, error: undefined } }));
      if (run?.status === 'running') this.#scheduleQaPoll(id);
    } catch (error) {
      this.#patchRuntime(id, (runtime) => ({ ...runtime, qa: { ...runtime.qa, loading: false, error: `탐색형 QA를 받지 못했습니다: ${messageOf(error)}` } }));
    }
  }

  #scheduleQaPoll(id: string): void {
    clearTimeout(this.#qaTimer);
    this.#qaTimer = setTimeout(() => {
      this.#qaTimer = undefined;
      const runtime = this.#state.runtime;
      // QA 탭을 보고 있을 때만 다시 받는다. 다른 탭으로 가면 들어올 때 다시 받는다
      if (runtime?.id !== id || runtime.tab !== 'qa') {
        if (runtime?.id === id) this.#state = { ...this.#state, runtime: { ...runtime, qa: { ...runtime.qa, run: undefined, loading: false } } };
        return;
      }
      void this.#loadQa(id);
    }, QA_POLL_MS);
    this.#qaTimer.unref?.();
  }

  #runtimeOpenUrl(id: string, url: string): void {
    const note = (text: string) => this.#patchRuntime(id, (runtime) => ({ ...runtime, note: text }));
    if (!browsable(url)) note(`열 수 없는 주소입니다: ${url}`);
    else if (!this.#openUrl) note(`브라우저를 열 수 없습니다: ${url}`);
    else {
      this.#openUrl(url);
      note(`브라우저로 열었습니다: ${url}`);
    }
  }

  async #runtimeEffect(effect: RuntimeEffect): Promise<void> {
    if (effect.type === 'close') {
      this.#closeRuntimeStream();
      return;
    }
    const id = this.#state.runtime?.id;
    if (!id) return;
    const note = (text: string) => this.#patchRuntime(id, (runtime) => ({ ...runtime, note: text }));
    try {
      switch (effect.type) {
        case 'service':
          await this.#call('setService')(id, effect.service, effect.on);
          note(effect.on ? `${effect.service}를 켜는 중입니다` : `${effect.service}를 껐습니다`);
          return;
        case 'boot':
          await this.#call('boot')(id);
          return;
        case 'open-url':
          this.#runtimeOpenUrl(id, effect.url);
          return;
        case 'preview': {
          const service = this.#state.runtime?.snapshot?.services.find((entry) => entry.name === effect.service);
          if (!service) return;
          this.#patchRuntime(id, (runtime) => ({ ...runtime, previews: { ...runtime.previews, [effect.service]: { loading: true } } }));
          try {
            const url = await this.#call('previewUrl')(id, service);
            this.#patchRuntime(id, (runtime) => ({ ...runtime, previews: { ...runtime.previews, [effect.service]: { url } } }));
            if (effect.open) this.#runtimeOpenUrl(id, url);
          } catch (error) {
            this.#patchRuntime(id, (runtime) => ({ ...runtime, previews: { ...runtime.previews, [effect.service]: { error: `주소를 받지 못했습니다: ${messageOf(error)}` } } }));
          }
          return;
        }
        case 'qa-load':
          await this.#loadQa(id);
          return;
        case 'qa-start':
          try {
            const run = await this.#call('startExploreQa')(id, effect.input);
            this.#patchRuntime(id, (runtime) => ({ ...runtime, qa: { ...runtime.qa, run, starting: false, error: undefined } }));
            this.#scheduleQaPoll(id);
          } catch (error) {
            this.#patchRuntime(id, (runtime) => ({ ...runtime, qa: { ...runtime.qa, starting: false, error: `시작하지 못했습니다: ${messageOf(error)}` } }));
          }
          return;
        case 'qa-stop':
          await this.#call('stopExploreQa')(id);
          await this.#loadQa(id);
          return;
        case 'qa-save': {
          const saved = await this.#call('saveExploreQa')(id, effect.service);
          const skipped = saved.skipped.length ? ` · 저장하지 못한 동작 ${saved.skipped.length}개(${saved.skipped.slice(0, 3).map((entry) => `${entry.index}번 ${entry.reason}`).join(', ')})` : '';
          note(`화면 확인으로 저장했습니다: ${saved.path}${skipped}`);
          return;
        }
        case 'qa-artifact': {
          const artifactUrl = this.#client.artifactUrl?.call(this.#client, id, effect.artifact);
          if (!artifactUrl) {
            note('이 스튜디오는 사진 주소를 주지 않습니다');
            return;
          }
          this.#runtimeOpenUrl(id, artifactUrl);
          return;
        }
        case 'load-repo': {
          if (effect.view === 'presubmit') {
            const submission = await this.#call('submission')(id);
            this.#patchRuntime(id, (runtime) => ({ ...runtime, repo: { ...runtime.repo, submission, loading: false, error: undefined } }));
            return;
          }
          const projectId = this.#state.runtime?.snapshot?.projectId;
          if (!projectId) {
            this.#patchRuntime(id, (runtime) => ({ ...runtime, repo: { ...runtime.repo, loading: false, error: '세션 정보를 아직 받지 못했습니다. 잠시 뒤 r로 다시 받으세요' } }));
            return;
          }
          const list = await this.#call('repository')(projectId, effect.view, effect.state);
          this.#patchRuntime(id, (runtime) => ({ ...runtime, repo: { ...runtime.repo, [effect.view]: list, loading: false, error: undefined } }));
          return;
        }
      }
    } catch (error) {
      const text = messageOf(error);
      if (effect.type === 'load-repo') this.#patchRuntime(id, (runtime) => ({ ...runtime, repo: { ...runtime.repo, loading: false, error: `받지 못했습니다: ${text}` } }));
      else note(`하지 못했습니다: ${text}`);
    }
  }

  // ─── 여러 AI 비교(#892) ───

  /** 비교 화면을 바꾼다. 그사이 닫혔으면 아무것도 하지 않는다 */
  #patchFleets(change: (fleets: FleetsState) => FleetsState): void {
    const fleets = this.#state.fleets;
    if (!fleets) return;
    this.#state = { ...this.#state, fleets: change(fleets) };
    this.#scheduleRender();
  }

  #openFleets(): void {
    if (!this.#client.fleets) {
      this.#state = { ...this.#state, fleets: undefined, message: '이 스튜디오는 여러 AI 비교를 지원하지 않습니다. 스튜디오를 새로 띄운 뒤 다시 엽니다' };
      return;
    }
    void this.#loadFleets();
  }

  /** 목록을 받는다. 고르던 비교는 id로 기억해 그대로 고른다 */
  async #loadFleets(): Promise<void> {
    try {
      const list = await this.#call('fleets')();
      this.#patchFleets((fleets) => {
        const id = fleets.fleets[fleets.row]?.id;
        const row = Math.max(0, list.findIndex((fleet) => fleet.id === id));
        // 보던 비교는 목록이 다시 받은 것보다 새로울 수 있다(보기는 따로 받는다)
        const detail = fleets.detail ? fleets.fleets.find((fleet) => fleet.id === fleets.detail) : undefined;
        const merged = detail && !list.some((fleet) => fleet.id === detail.id) ? [detail, ...list] : list;
        return { ...fleets, fleets: merged, loading: false, error: undefined, row: Math.min(row, Math.max(0, merged.length - 1)) };
      });
    } catch (error) {
      this.#patchFleets((fleets) => ({ ...fleets, loading: false, error: messageOf(error) }));
    }
    this.#scheduleFleetPoll();
  }

  /** 비교 하나를 다시 받아 목록의 것을 바꾼다 */
  async #loadFleet(id: string): Promise<void> {
    try {
      const fresh = await this.#call('fleet')(id);
      this.#patchFleets((fleets) => ({ ...fleets, fleets: fleets.fleets.some((fleet) => fleet.id === id) ? fleets.fleets.map((fleet) => (fleet.id === id ? fresh : fleet)) : [fresh, ...fleets.fleets] }));
    } catch (error) {
      this.#patchFleets((fleets) => ({ ...fleets, note: `비교를 받지 못했습니다: ${messageOf(error)}` }));
    }
    this.#scheduleFleetPoll();
  }

  /** 보는 비교(보기면 그것, 목록이면 전체)에 진행 중인 참가자가 있으면 조금 뒤 다시 받는다 */
  #scheduleFleetPoll(): void {
    clearTimeout(this.#fleetTimer);
    this.#fleetTimer = undefined;
    const fleets = this.#state.fleets;
    if (!fleets || this.#restored || fleets.mode === 'new') return;
    const shown = fleets.mode === 'detail' ? fleets.fleets.filter((fleet) => fleet.id === fleets.detail) : fleets.fleets;
    const live = shown.some((fleet) => fleet.members.some((member) => member.status === 'booting' || member.status === 'running'));
    if (!live) return;
    this.#fleetTimer = setTimeout(() => {
      this.#fleetTimer = undefined;
      const now = this.#state.fleets;
      if (!now) return;
      if (now.mode === 'detail' && now.detail) void this.#loadFleet(now.detail);
      else if (now.mode === 'list') void this.#loadFleets();
    }, FLEET_POLL_MS);
    this.#fleetTimer.unref?.();
  }

  /** 새 비교 입력에 쓸 프로젝트와 고를 AI(스튜디오가 허용한 것, 계정이 둘 이상인 CLI는 계정마다) */
  async #loadFleetForm(): Promise<void> {
    try {
      const [projects, rules, accounts] = await Promise.all([this.#client.projects(), this.#client.rules(), this.#client.accounts().catch((): DeskAccount[] => this.#accounts)]);
      const usable = projects.filter((project) => !project.error).map(({ id, name }) => ({ id, name }));
      // 데모는 비교할 후보가 아니다(스튜디오 FLEET_MODES와 같다). 비교는 세션 터미널에서 돌므로 터미널로 띄울 수 있는 AI만 보인다
      const options = fleetOptions(rules.allowed.filter((backend) => TERMINAL_BACKENDS.includes(backend)), accounts);
      const at = Math.max(0, usable.findIndex((project) => project.name === deskSessions(this.#state.items)[this.#state.selected]?.projectName));
      this.#patchFleets((fleets) =>
        fleets.form ? { ...fleets, form: { ...fleets.form, loading: false, projects: usable, projectIndex: at, options, ...(usable.length === 0 ? { error: '프로젝트가 없습니다' } : {}) } } : fleets,
      );
    } catch (error) {
      this.#patchFleets((fleets) => (fleets.form ? { ...fleets, form: { ...fleets.form, loading: false, error: `목록을 받지 못했습니다: ${messageOf(error)}` } } : fleets));
    }
  }

  async #fleetsEffect(effect: FleetsEffect): Promise<void> {
    const note = (text: string) => this.#patchFleets((fleets) => ({ ...fleets, note: text }));
    switch (effect.type) {
      case 'close':
        clearTimeout(this.#fleetTimer);
        this.#fleetTimer = undefined;
        return;
      case 'reload':
        await this.#loadFleets();
        return;
      case 'detail':
        await this.#loadFleet(effect.id);
        return;
      case 'form':
        clearTimeout(this.#fleetTimer);
        await this.#loadFleetForm();
        return;
      case 'create': {
        try {
          const made = await this.#call('createFleet')({ projectId: effect.projectId, request: effect.request, candidates: effect.candidates });
          this.#discardDraft('fleet');
          this.#patchFleets((fleets) => ({ ...fleets, mode: 'detail', detail: made.id, member: 0, form: undefined, fleets: [made, ...fleets.fleets.filter((fleet) => fleet.id !== made.id)], note: `참가자 ${made.members.length}명에게 보냈습니다` }));
          // 참가자 세션이 카드·사이드바에 바로 보이게 목록을 다시 받는다
          void this.#poll();
        } catch (error) {
          this.#patchFleets((fleets) => (fleets.form ? { ...fleets, form: { ...fleets.form, sending: false, error: `만들지 못했습니다: ${messageOf(error)}` } } : fleets));
        }
        this.#scheduleFleetPoll();
        return;
      }
      case 'winner': {
        try {
          const chosen = await this.#call('chooseFleetWinner')(effect.id, effect.sessionId);
          this.#patchFleets((fleets) => ({ ...fleets, fleets: fleets.fleets.map((fleet) => (fleet.id === chosen.id ? chosen : fleet)), note: '승자를 골랐습니다' }));
        } catch (error) {
          note(`승자를 고르지 못했습니다: ${messageOf(error)}`);
        }
        return;
      }
      case 'delete': {
        try {
          await this.#call('deleteFleet')(effect.id);
          this.#patchFleets((fleets) => {
            const rest = fleets.fleets.filter((fleet) => fleet.id !== effect.id);
            return { ...fleets, fleets: rest, mode: 'list', detail: undefined, member: 0, row: Math.min(fleets.row, Math.max(0, rest.length - 1)), note: '비교와 참가자 세션을 지웠습니다' };
          });
          void this.#poll();
        } catch (error) {
          note(`지우지 못했습니다: ${messageOf(error)}`);
        }
        return;
      }
      case 'open': {
        const placed = placeMembers(this.#state, effect.sessionIds);
        if ('error' in placed) {
          note(placed.error);
          return;
        }
        clearTimeout(this.#fleetTimer);
        this.#fleetTimer = undefined;
        this.#state = { ...removeSessions(this.#state, new Set(effect.sessionIds)), ...placed, grid: PRESET_GRIDS[placed.layout], fleets: undefined, view: undefined, zoom: false, message: `참가자 ${effect.sessionIds.length}명의 작업 복사본을 칸에 열었습니다` };
        this.#slotsChanged();
        this.#saveLayout();
        this.#scheduleRender();
        return;
      }
    }
  }

  /** 기록 화면·세션 자세히의 API. 옛 손님이 그 API를 모르면 부를 때 실패로 알린다(화면은 까닭을 보인다) */
  #call<K extends RecordsCall | PlansCall | RequirementsCall | FleetsCall | RuntimeCall | FolderCall | ChangesCall>(name: K): StudioClient[K] {
    const method = this.#client[name];
    if (method) return method.bind(this.#client) as StudioClient[K];
    return (async () => {
      throw new Error('이 스튜디오는 이 기능을 지원하지 않습니다. 스튜디오를 새로 띄운 뒤 다시 엽니다');
    }) as unknown as StudioClient[K];
  }

  /** 기록 화면을 채운다: 프로젝트 목록(토큰 보고서용)과 계정 이름, 그리고 AI별 결과(#891) */
  async #openRecords(): Promise<void> {
    const [projects, accounts] = await Promise.all([
      this.#client.projects().catch(() => [] as Array<{ id: string; name: string; error?: string }>),
      this.#client.accounts().catch((): DeskAccount[] => []),
    ]);
    const records = this.#state.records;
    if (!records) return;
    const usable = projects.filter((project) => !project.error).map((project) => ({ id: project.id, name: project.name }));
    const name = deskSessions(this.#state.items)[this.#state.selected]?.projectName;
    const names = Object.fromEntries(accounts.map((account) => [account.id, account.name]));
    this.#state = { ...this.#state, records: { ...records, projects: usable, projectIndex: Math.max(0, usable.findIndex((project) => project.name === name)), names } };
    await this.#loadRecords(statsLoad(records, Date.now()));
  }

  async #loadRecords(load: RecordsLoad): Promise<void> {
    try {
      if (load.kind === 'stats') {
        const stats = await this.#call('routingStats')(load.from);
        const records = this.#state.records;
        // 그사이 기간을 바꿨으면 버린다(새 기간의 답이 따로 온다)
        if (records && records.range === load.range) this.#state = { ...this.#state, records: { ...records, stats, statsError: undefined, loading: false } };
      } else {
        const report = await this.#call('tokenReport')(load.projectId, load.from);
        const records = this.#state.records;
        // 그사이 다른 프로젝트를 골랐으면 버린다
        if (records && records.projects[records.projectIndex]?.id === load.projectId) this.#state = { ...this.#state, records: { ...records, report, reportError: undefined, loading: false } };
      }
    } catch (error) {
      const records = this.#state.records;
      const stale = load.kind === 'stats' ? records?.range !== load.range : records?.projects[records.projectIndex]?.id !== load.projectId;
      if (records && !stale) this.#state = { ...this.#state, records: { ...records, ...(load.kind === 'stats' ? { statsError: messageOf(error) } : { reportError: messageOf(error) }), loading: false } };
    }
    this.#scheduleRender();
  }

  /** 세션 자세히의 일을 서버에 보낸다(#891). 답이 오기 전에 다른 세션의 자세히로 바뀌었으면 버린다 */
  async #detailAction(action: DetailAction): Promise<void> {
    const id = this.#state.detail?.id;
    if (!id) return;
    const update = (patch: Partial<DetailState>) => {
      const detail = this.#state.detail;
      if (detail?.id === id) this.#state = { ...this.#state, detail: { ...detail, ...patch } };
      this.#scheduleRender();
    };
    const fail = (what: string) => (error: unknown) => update({ busy: undefined, message: `${what}: ${messageOf(error)}` });
    // 근거는 sha마다 따로 둔다. 그사이 다른 체크포인트를 골라도 늦게 온 답이 그 자리에 보이지 않는다(#1983)
    const evidence = async (sha: string) => {
      const put = (load: EvidenceLoad) => update({ evidence: { ...this.#state.detail?.evidence, [sha]: load } });
      put({});
      try {
        put({ view: await this.#call('checkpointEvidence')(id, sha) });
      } catch (error) {
        put({ error: messageOf(error) });
      }
    };
    const reload = async () => {
      try {
        const snapshot = await this.#call('session')(id);
        const detail = this.#state.detail;
        const count = detail?.tab === 'checkpoints' ? snapshot.checkpoints.length : Number.POSITIVE_INFINITY;
        const selected = detail ? Math.max(0, Math.min(detail.selected, count - 1)) : 0;
        update({ snapshot, loading: false, error: undefined, ...(detail ? { selected } : {}) });
        const current = this.#state.detail;
        const sha = current?.id === id && current.tab === 'checkpoints' ? snapshot.checkpoints[selected]?.sha : undefined;
        // 한 체크포인트의 근거는 바뀌지 않는다. 받아 둔 것이 없을 때만 부른다(r은 받아 둔 것을 비운다)
        if (sha && !current?.evidence?.[sha]?.view) await evidence(sha);
      } catch (error) {
        update({ loading: false, error: messageOf(error) });
      }
    };
    switch (action.kind) {
      case 'copyDraft':
        // 밖 터미널의 클립보드로 보낸다(OSC 52). 서버는 부르지 않는다
        this.#io.write(`\x1b]52;c;${Buffer.from(action.text).toString('base64')}\x07`);
        return;
      case 'load':
        await reload();
        return;
      case 'evidence':
        await evidence(action.sha);
        return;
      case 'checkChanges':
        // 확인 선언 변경 허용(#916, ADR-164): 터미널 세션의 다음 요청 하나에 켜고 끈다
        await this.#call('allowCheckChanges')(id, action.allow).then(
          (armed) =>
            update({
              busy: undefined,
              checkChangesArmed: armed,
              message: armed ? '켰습니다. 이 세션의 다음 요청 하나가 바뀐 확인 선언으로 검증합니다' : '껐습니다',
            }),
          fail(action.allow ? '켜지 못했습니다' : '끄지 못했습니다'),
        );
        return;
      case 'patch':
        try {
          const files = parsePatch(await this.#call('checkpointPatch')(id, action.sha));
          const patch = this.#state.detail?.patch;
          if (patch?.sha === action.sha) update({ patch: { ...patch, files, loading: false } });
        } catch (error) {
          const patch = this.#state.detail?.patch;
          if (patch?.sha === action.sha) update({ patch: { ...patch, loading: false, error: messageOf(error) } });
        }
        return;
      case 'restore':
        await this.#call('restoreCheckpoint')(id, action.sha).then(
          () => update({ busy: undefined, message: '되돌리기를 시작했습니다. 끝나면 체크포인트 목록이 바뀝니다(r로 다시 부릅니다)' }),
          fail('되돌리지 못했습니다'),
        );
        await reload();
        return;
      case 'reverify':
        await this.#call('reverify')(id, action.sha).then(
          () => update({ busy: undefined, message: '다시 검증을 시작했습니다. 결과는 끝난 뒤 r로 다시 불러 봅니다' }),
          fail('다시 검증하지 못했습니다'),
        );
        return;
      case 'delete':
        try {
          await this.#call('deleteSession')(id);
          const title = this.#state.detail?.title ?? id;
          // 지운 세션이 칸에 있으면 비운다
          const slots = this.#state.slots.map((slot) => (slot === id ? undefined : slot));
          this.#state = { ...removeSessions(this.#state, new Set([id])), detail: undefined, slots, message: `세션을 지웠습니다: ${title}` };
          this.#slotsChanged();
          this.#saveLayout();
          void this.#poll();
          this.#scheduleRender();
        } catch (error) {
          fail('지우지 못했습니다')(error);
        }
        return;
      case 'exportPreview':
        try {
          update({ preview: await this.#call('exportPreview')(id), previewError: undefined });
        } catch (error) {
          update({ previewError: messageOf(error) });
        }
        return;
      case 'export':
        try {
          const result = await this.#call('exportSession')(id, action.pullRequest);
          const pr = result.pullRequest;
          const text = pr
            ? pr.created
              ? 'PR을 만들었습니다'
              : pr.updated
                ? '이미 열린 PR의 본문을 지금 상태로 고쳤습니다'
                : '이미 열린 PR에 올렸습니다'
            : result.pullRequestError
              ? `브랜치를 올렸지만 PR을 만들지 못했습니다: ${result.pullRequestError}`
              : `브랜치를 올렸습니다(커밋 ${result.commits}개${result.forced ? ', 되돌린 기록으로 맞춤' : ''})`;
          update({ busy: undefined, result: { text, ...(pr ? { url: pr.url } : {}) } });
          await reload();
        } catch (error) {
          fail('올리지 못했습니다')(error);
        }
        return;
      case 'review':
        await this.#call('reviewRound')(id, action.restart).then(
          () => update({ busy: undefined, message: 'AI 리뷰를 시작했습니다. 진행은 r로 다시 불러 봅니다' }),
          fail('AI 리뷰를 돌리지 못했습니다'),
        );
        return;
      case 'resolve':
        try {
          await this.#call('resolveFinding')(id, { round: action.round, findingIndex: action.findingIndex, reason: action.reason });
          update({ busy: undefined, message: '지적을 오탐으로 닫았습니다' });
          await reload();
        } catch (error) {
          fail('지적을 닫지 못했습니다')(error);
        }
        return;
    }
  }

  // ─── 작업 나누기 화면(#893) ───

  /** 작업 나누기 화면을 바꾼다. 그사이 닫혔으면 아무것도 하지 않는다 */
  #patchPlans(change: (plans: PlansState) => PlansState): void {
    const plans = this.#state.plans;
    if (!plans) return;
    this.#state = { ...this.#state, plans: change(plans) };
    this.#scheduleRender();
  }

  #openPlans(): void {
    if (!this.#client.plans) {
      this.#state = { ...this.#state, plans: undefined, message: '이 스튜디오는 작업 나누기를 지원하지 않습니다. 스튜디오를 새로 띄운 뒤 다시 엽니다' };
      return;
    }
    this.#patchPlans((plans) => ({ ...plans, accounts: this.#accounts }));
    void this.#loadPlans();
    clearInterval(this.#plansTimer);
    // 열려 있는 동안 레인 상태가 바뀌므로 다시 받는다. 닫으면 멈춘다
    this.#plansTimer = setInterval(() => {
      if (!this.#state.plans) {
        clearInterval(this.#plansTimer);
        this.#plansTimer = undefined;
        return;
      }
      void this.#loadPlans();
    }, PLANS_POLL_MS);
    this.#plansTimer.unref?.();
  }

  /** 지금 모드에 맞게 목록이나 계획 하나를 받는다. 새 계획을 쓰는 중이면 받지 않는다 */
  async #loadPlans(): Promise<void> {
    const plans = this.#state.plans;
    if (!plans || plans.mode === 'new' || this.#plansFetching) return;
    this.#plansFetching = true;
    try {
      if (plans.mode === 'detail' && plans.detail) {
        const id = plans.detail.id;
        const plan = await this.#call('plan')(id);
        if (this.#restored) return;
        this.#patchPlans((current) => (current.mode === 'detail' && current.detail?.id === id ? { ...current, detail: plan, loading: false, error: undefined } : current));
      } else {
        const list = await this.#call('plans')();
        if (this.#restored) return;
        this.#patchPlans((current) => (current.mode === 'list' ? { ...current, list, loading: false, error: undefined, row: Math.max(0, Math.min(current.row, list.length - 1)) } : current));
      }
    } catch (error) {
      if (this.#restored) return;
      const gone = error instanceof StudioRequestError && error.status === 404;
      this.#patchPlans((current) =>
        gone && current.mode === 'detail'
          ? { ...current, mode: 'list', detail: undefined, note: '계획이 없어졌습니다' }
          : { ...current, loading: false, error: `계획을 받지 못했습니다: ${messageOf(error)}` },
      );
    } finally {
      this.#plansFetching = false;
    }
  }

  /** 받은 계획으로 보는 계획과 목록의 그 줄을 바꾼다 */
  #showPlan(plan: DeskPlan, note?: string): void {
    this.#patchPlans((plans) => ({
      ...plans,
      ...(plans.mode === 'detail' && plans.detail?.id === plan.id ? { detail: plan } : {}),
      ...(plans.list ? { list: plans.list.map((entry) => (entry.id === plan.id ? plan : entry)) } : {}),
      ...(note ? { note } : {}),
    }));
  }

  /** 막 만든 계획의 보기로 간다 */
  #showNewPlan(plan: DeskPlan): void {
    this.#patchPlans((plans) => ({ ...plans, mode: 'detail', form: undefined, detail: plan, lane: 0, list: [plan, ...(plans.list ?? []).filter((entry) => entry.id !== plan.id)] }));
  }

  async #plansEffect(effect: PlansEffect): Promise<void> {
    if (effect.type === 'close') {
      clearInterval(this.#plansTimer);
      this.#plansTimer = undefined;
      return;
    }
    const note = (text: string) => this.#patchPlans((plans) => ({ ...plans, note: text }));
    try {
      switch (effect.type) {
        case 'list':
        case 'detail':
          await this.#loadPlans();
          return;
        case 'projects': {
          const projects = (await this.#client.projects()).filter((project) => !project.error);
          this.#patchPlans((plans) => (plans.form ? { ...plans, form: { ...plans.form, projects } } : plans));
          if (projects.length === 0) note('프로젝트가 없습니다');
          return;
        }
        case 'create': {
          try {
            const plan = await this.#call('createPlan')(effect.projectId, effect.request);
            this.#discardDraft(`plan:${effect.projectId}`);
            this.#showNewPlan(plan);
          } catch (error) {
            this.#patchPlans((plans) => ({ ...plans, ...(plans.form ? { form: { ...plans.form, sending: false } } : {}), note: `계획을 만들지 못했습니다: ${messageOf(error)}` }));
          }
          return;
        }
        case 'create-file': {
          try {
            this.#showNewPlan(await this.#call('createFilePlan')(effect.projectId, effect.planFile, false));
          } catch (error) {
            // 명세의 문제는 줄마다 하나씩 온다. 한 줄로 접지 않고 모두 보인다
            this.#patchPlans((plans) => (plans.form ? { ...plans, form: { ...plans.form, sending: false, problems: messageOf(error).split('\n') } } : plans));
          }
          return;
        }
        case 'answer-task':
          this.#showPlan(await this.#call('answerPlanTask')(effect.id, effect.taskId, effect.approve), effect.approve ? '작업을 시작하게 했습니다' : '작업을 거절했습니다');
          return;
        case 'approve':
          this.#showPlan(await this.#call('approvePlan')(effect.id, effect.publishIssues), effect.publishIssues ? '승인했습니다. 레인이 시작되고 이슈를 올립니다' : '승인했습니다. 레인이 시작됩니다');
          return;
        case 'reject':
          this.#showPlan(await this.#call('rejectPlan')(effect.id), '거부했습니다');
          return;
        case 'resume': {
          const plan = await this.#call('resumePlan')(effect.id);
          this.#showPlan(plan, plan.source === 'file' ? '확인되지 않은 작업부터 이어서 돌립니다' : '통합을 다시 시작했습니다');
          return;
        }
        case 'delete':
          await this.#call('deletePlan')(effect.id);
          note('계획을 지웠습니다');
          await this.#loadPlans();
          return;
        case 'lane-choices': {
          const [backends, accounts] = await Promise.all([this.#call('laneBackends')(), this.#client.accounts().catch((): DeskAccount[] => this.#accounts)]);
          const choices: LaneChoice[] = [{ backend: '', label: '세션과 같음(계획 기본)' }];
          for (const backend of backends) {
            choices.push({ backend, label: backendLabel(backend) });
            // 기본 계정(id가 CLI 이름)은 위의 AI 줄과 같다
            for (const account of accounts) if (account.backend === backend && !account.builtin && account.id !== backend) choices.push({ backend, accountId: account.id, label: `${backendLabel(backend)} · ${account.name}` });
          }
          this.#patchPlans((plans) => {
            const lane = plans.detail?.lanes.find((entry) => entry.id === plans.picker?.laneId);
            const index = lane ? choices.findIndex((choice) => choice.backend === (lane.backend ?? '') && (choice.accountId ?? '') === (lane.accountId ?? '')) : -1;
            return { ...plans, choices, accounts, ...(plans.picker ? { picker: { ...plans.picker, index: Math.max(0, index) } } : {}) };
          });
          return;
        }
        case 'lane':
          this.#showPlan(await this.#call('setLane')(effect.id, effect.laneId, effect.backend, effect.accountId), '레인 AI·계정을 바꿨습니다');
          return;
        case 'open':
          this.#openFromPlans([effect.sessionId]);
          return;
        case 'grid':
          this.#openFromPlans(effect.sessionIds);
          return;
        case 'open-url':
          if (!browsable(effect.url)) note('브라우저로 열 수 없는 주소입니다');
          else if (this.#openUrl) this.#openUrl(effect.url);
          else note(`브라우저를 열 수 없습니다: ${effect.url}`);
          return;
      }
    } catch (error) {
      note(messageOf(error));
    }
  }

  /**
   * 작업 나누기 화면을 닫고 레인 세션을 칸에 연다. 하나면 고른 칸에(이미 칸에 있으면 그 칸으로 간다),
   * 여럿이면 칸 수를 2·4로 늘려 나란히 연다. 셸 칸은 그대로 두고 남은 칸에 놓는다
   */
  #openFromPlans(ids: readonly string[]): void {
    clearInterval(this.#plansTimer);
    this.#plansTimer = undefined;
    const state: DeskState = { ...this.#state, plans: undefined, view: undefined, usageBack: undefined };
    if (ids.length === 1) {
      const id = ids[0]!;
      const opened = openSession(state, id, { how: 'focus' });
      if (opened.result === 'shell-taken' || opened.result === 'full') {
        this.#state = { ...state, message: SHELL_TAKEN };
      } else {
        this.#state = opened.state;
        if (opened.result === 'already') {
          if (opened.state.tab !== state.tab) this.#apply({ type: 'layout' });
          this.#apply({ type: 'reopen', id });
        } else this.#apply({ type: 'open', slot: opened.state.focus, id });
      }
      this.#scheduleRender();
      return;
    }
    const layout: PaneLayout = ids.length <= 2 ? 2 : 4;
    // 직접 나눈 배치의 다섯째 뒤 셸은 앞 네 자리로 옮긴다
    const gathered = gatherShells(state.slots);
    if (!gathered) {
      this.#state = { ...state, message: TOO_MANY_SHELLS };
      this.#scheduleRender();
      return;
    }
    const slots = gathered.map((id, slot) => (slot < layout && isShellId(id) ? id : undefined));
    let at = 0;
    for (const id of ids) {
      while (at < layout && slots[at] !== undefined) at++;
      if (at >= layout) break;
      slots[at] = id;
    }
    // 가려 둔 셸 칸(배치 밖)은 그대로 둔다
    for (let slot = layout; slot < gathered.length; slot++) if (isShellId(gathered[slot])) slots[slot] = gathered[slot];
    // 나란히 여는 길: 다른 탭에 있던 참가 세션은 그 탭에서 뺀다(ADR-375)
    this.#state = { ...removeSessions(state, new Set(ids)), layout, grid: PRESET_GRIDS[layout], slots, focus: 0, zoom: false };
    this.#apply({ type: 'layout' });
    this.#scheduleRender();
  }

  // ─── 요구사항·문서 화면(#894) ───

  #openRequirements(id: string, title: string): void {
    if (!this.#client.requirements) {
      this.#say('이 스튜디오는 요구사항 화면을 지원하지 않습니다. 스튜디오를 새로 띄운 뒤 다시 엽니다');
      return;
    }
    const opened = openRequirements({ sessionId: id, title });
    // 덮는 화면은 하나만 둔다
    clearInterval(this.#plansTimer);
    this.#plansTimer = undefined;
    this.#state = { ...this.#state, requirements: opened.state, records: undefined, detail: undefined, plans: undefined, help: false, message: undefined };
    for (const effect of opened.effects) void this.#requirementsEffect(effect);
    this.#scheduleRender();
  }

  /** 요구사항 화면을 바꾼다. 그사이 닫혔거나 다른 세션의 화면이면 아무것도 하지 않는다 */
  #patchRequirements(sessionId: string, change: (state: RequirementsState) => RequirementsState): void {
    const current = this.#state.requirements;
    if (!current || current.sessionId !== sessionId) return;
    this.#state = { ...this.#state, requirements: change(current) };
    this.#scheduleRender();
  }

  async #loadRequirementsTab(sessionId: string, tab: RequirementsTab): Promise<void> {
    try {
      const value =
        tab === 'spec'
          ? { spec: await this.#call('requirements')(sessionId) }
          : tab === 'tests'
            ? { tests: await this.#call('tests')(sessionId) }
            : tab === 'docs'
              ? { docs: await this.#call('docs')(sessionId) }
              : { status: await this.#call('projectStatus')(sessionId) };
      this.#patchRequirements(sessionId, (state) => loaded(state, tab, value));
    } catch (error) {
      this.#patchRequirements(sessionId, (state) => loaded(state, tab, { error: messageOf(error) }));
    }
  }

  async #requirementsEffect(effect: RequirementsEffect): Promise<void> {
    const current = this.#state.requirements;
    if (!current) return;
    const sessionId = current.sessionId;
    const note = (text: string) => this.#patchRequirements(sessionId, (state) => ({ ...state, note: text }));
    switch (effect.type) {
      case 'load':
        await this.#loadRequirementsTab(sessionId, effect.tab);
        return;
      case 'doc':
        try {
          const content = await this.#call('doc')(sessionId, effect.path);
          this.#patchRequirements(sessionId, (state) => (state.reader?.path === effect.path ? { ...state, reader: { ...state.reader, content, error: undefined } } : state));
        } catch (error) {
          this.#patchRequirements(sessionId, (state) => (state.reader?.path === effect.path ? { ...state, reader: { ...state.reader, error: messageOf(error) } } : state));
        }
        return;
      case 'work':
        await this.#work(sessionId, effect.text);
        return;
      case 'edit':
        await this.#edit(this.#requirementsHost, sessionId, effect.path);
        return;
      case 'verify':
      case 'unverify':
      case 'apply-draft':
        try {
          const spec =
            effect.type === 'verify'
              ? await this.#call('verifyRequirement')(sessionId, effect.requirementId, effect.note)
              : effect.type === 'unverify'
                ? await this.#call('clearVerification')(sessionId, effect.requirementId)
                : await this.#call('applyRequirements')(sessionId, current.spec?.draft ?? { requirements: [] });
          const done = effect.type === 'verify' ? `${effect.requirementId}에 사람 확인을 남겼습니다` : effect.type === 'unverify' ? `${effect.requirementId}의 사람 확인을 지웠습니다` : `${REQUIREMENTS_FILE}로 저장했습니다`;
          this.#patchRequirements(sessionId, (state) => ({ ...loaded(state, 'spec', { spec }), ...(effect.type === 'apply-draft' ? { draft: false, row: 0 } : {}), note: done }));
        } catch (error) {
          note(`하지 못했습니다: ${messageOf(error)}`);
        }
        return;
    }
  }

  /**
   * "이 요구사항으로 작업"(#894): 화면을 닫고 세션을 칸에 연 뒤(이미 있으면 그 칸) 글을 CLI 입력 칸에 넣는다. 보내기(Enter)는 사람이 한다.
   * 안쪽 CLI가 붙여넣기 표지를 켜면 여러 줄 그대로 붙여 넣고, 켜지 않으면 줄바꿈을 띄어쓰기로 바꾼다(줄바꿈이 곧 보내기가 되지 않게)
   */
  async #work(
    sessionId: string,
    text: string,
    say: { done: string; blocked: (text: string) => void } = {
      done: '작업 글을 칸에 넣었습니다. 살펴보고 Enter로 보냅니다',
      blocked: (note) => this.#patchRequirements(sessionId, (current) => ({ ...current, note })),
    },
  ): Promise<void> {
    const state = this.#state;
    const opened_ = openSession(state, sessionId, { how: 'non-shell' });
    if (opened_.result === 'full' || opened_.result === 'shell-taken') {
      say.blocked('모든 칸에 셸이 돌고 있습니다. 칸을 하나 비운 뒤 다시 합니다');
      return;
    }
    const next = opened_.state;
    // 요구사항(#894)·지금 변경(#924) 화면을 닫고 그 칸을 보인다
    this.#state = { ...next, requirements: undefined, changes: undefined, inside: undefined, view: undefined, zoom: next.tab === state.tab ? state.zoom === true && next.focus === state.focus : next.zoom };
    // 끝났거나 열지 못한 터미널이면 다시 연다
    if (this.#closed.delete(sessionId)) this.#sizes.delete(sessionId);
    this.#slotsChanged();
    this.#saveLayout();
    this.#render();
    const opened = await (this.#opening.get(sessionId) ?? Promise.resolve(true));
    if (!opened || this.#restored) {
      this.#say('터미널을 열지 못해 작업 글을 넣지 못했습니다');
      return;
    }
    // 막 뜬 CLI는 붙여넣기 표지를 조금 뒤에 켠다. 잠깐 기다려 본다
    const pane = () => this.#panes.get(sessionId);
    for (let waited = 0; waited < WORK_PASTE_WAIT_MS && !pane()?.modes().bracketedPaste; waited += 100) await new Promise((resolve) => setTimeout(resolve, 100));
    if (this.#restored) return;
    const bracketed = pane()?.modes().bracketedPaste === true;
    this.#send(sessionId, bracketed ? `\x1b[200~${text}\x1b[201~` : text.replace(/\r\n?|\n/g, ' '));
    this.#say(say.done);
  }

  /**
   * 문서를 편집기로 고친다(#894): 스튜디오에서 받은 글을 임시 파일에 두고, 화면과 raw 모드를 내려놓은 채 편집기를 띄운다.
   * 끝나면 화면을 되돌리고, 바뀌었으면 스튜디오에 쓴다. 쓰지 못하면 고친 글을 그 파일에 남기고 자리를 알린다
   */
  async #edit(host: RequirementsHost, sessionId: string, path: string): Promise<void> {
    if (this.#editing) return;
    const say = (text: string) => this.#patchRequirements(sessionId, (state) => ({ ...state, note: text }));
    let original: string;
    try {
      original = await this.#call('doc')(sessionId, path);
    } catch (error) {
      if (path === REQUIREMENTS_FILE && error instanceof StudioRequestError && error.status === 404) original = REQUIREMENTS_TEMPLATE;
      else {
        say(`문서를 받지 못했습니다: ${messageOf(error)}`);
        return;
      }
    }
    if (this.#restored || this.#state.requirements?.sessionId !== sessionId) return;
    let dir: string;
    let file: string;
    try {
      dir = mkdtempSync(join(host.tmpDir ?? tmpdir(), 'b-studio-edit-'));
      file = join(dir, basename(path) || 'doc.md');
      writeFileSync(file, original, { mode: 0o600 });
    } catch (error) {
      say(`임시 파일을 만들지 못했습니다: ${messageOf(error)}`);
      return;
    }
    let code: number;
    this.#editing = true;
    this.#suspendScreen();
    try {
      code = host.editor(file);
    } catch (error) {
      code = -1;
      say(`편집기를 띄우지 못했습니다: ${messageOf(error)}`);
    } finally {
      this.#resumeScreen();
      this.#editing = false;
    }
    let edited: string;
    try {
      edited = readFileSync(file, 'utf8');
    } catch (error) {
      say(`고친 글을 읽지 못했습니다: ${messageOf(error)}`);
      return;
    }
    const cleanup = () => rmSync(dir, { recursive: true, force: true });
    if (edited === original) {
      cleanup();
      if (code === 0) say('바뀐 것이 없습니다');
      else if (code !== -1) say(`편집기가 ${code}로 끝났습니다. 저장하지 않았습니다`);
      return;
    }
    if (code !== 0) {
      say(`편집기가 ${code}로 끝나 저장하지 않았습니다. 고친 글은 ${file}에 남겨 두었습니다`);
      return;
    }
    try {
      await this.#call('saveDoc')(sessionId, path, edited);
    } catch (error) {
      say(`저장하지 못했습니다: ${messageOf(error)} · 고친 글은 ${file}에 남겨 두었습니다`);
      return;
    }
    cleanup();
    say(`${path}를 저장했습니다`);
    // 고친 문서를 쓰는 탭을 다시 읽는다
    const state = this.#state.requirements;
    if (!state || state.sessionId !== sessionId) return;
    const reload: RequirementsEffect[] = [];
    if (path === REQUIREMENTS_FILE) reload.push({ type: 'load', tab: 'spec' });
    if (state.docs) reload.push({ type: 'load', tab: 'docs' });
    if (state.reader?.path === path) reload.push({ type: 'doc', path });
    for (const effect of reload) await this.#requirementsEffect(effect);
  }

  /**
   * 편집기 같은 다른 프로그램에 터미널을 넘긴다: Kitty 그림·마우스·포커스 알림을 끄고 대체 화면과 raw 모드를 나간다.
   * 편집기는 동기로 띄우므로(spawnSync) 그동안 이벤트 루프가 멈춰 움짤 시계·사용량·사이드바 폴링·통로가 화면에 쓰지 않는다.
   * 그사이 쌓인 일은 되돌린 뒤 처음부터 다시 그린 화면 위에서 이어진다
   */
  #suspendScreen(): void {
    this.#io.write((this.#state.kitty?.clear() ?? '') + (this.#animate ? FOCUS_OFF : '') + (this.#mouseOn ? MOUSE_OFF : '') + LEAVE_SCREEN);
    this.#io.setRaw(false);
  }

  /** 넘겼던 터미널을 되찾아 처음부터 다시 그린다 */
  #resumeScreen(): void {
    this.#io.setRaw(true);
    this.#io.write(ENTER_SCREEN + (this.#mouseOn ? MOUSE_ON : '') + (this.#animate ? FOCUS_ON : ''));
    this.#prevFrame = [];
    this.#render();
  }

  // ─── 설정 화면(#890) ───

  /** 설정 화면을 바꾼다. 그사이 닫혔으면 아무것도 하지 않는다 */
  #patchSettings(change: (settings: SettingsState) => SettingsState): void {
    const settings = this.#state.settings;
    if (!settings) return;
    this.#state = { ...this.#state, settings: change(settings) };
    this.#scheduleRender();
  }

  /** 키 처리가 연 설정 화면에 desk.json의 값과 그림 목록을 채우고, 계정·규칙을 받는다 */
  #openSettings(): void {
    const host = this.#settingsHost;
    if (!host) {
      this.#state = { ...this.#state, settings: undefined };
      this.#say('이 desk는 설정 화면을 열 수 없습니다. jangseung으로 다시 여세요');
      return;
    }
    let config: DeskConfig = {};
    let sprites: string[] = [];
    try {
      config = host.loadConfig();
    } catch {
      // 읽지 못한 설정은 기본값으로 보인다. 바꾸면 새로 쓴다
    }
    try {
      sprites = host.spriteFiles();
    } catch {
      // 그림 폴더가 없으면 고를 그림이 없다
    }
    // 여는 사이 이미 바꾼 값(같은 입력 조각에서 친 키)이 파일 값보다 앞선다
    const opened = this.#state.settings ?? openSettings({ config: {}, sprites: [] });
    this.#state = { ...this.#state, settings: { ...opened, config: { ...config, ...opened.config }, sprites }, help: false, message: undefined };
    this.#refreshFeatures(host);
    void this.#loadSettings(host);
  }

  /** 기능의 지금 값을 다시 읽어 설정 화면과 키 처리에 함께 준다 */
  #refreshFeatures(host: SettingsHost): void {
    const features = host.features?.(this.#state.experimental);
    if (!features) return;
    this.#state = { ...this.#state, features: features.rows };
    this.#patchSettings((settings) => ({ ...settings, features: features.rows, featureNotes: features.notes }));
  }

  #saveFeature(host: SettingsHost, id: FeatureId, on: boolean): void {
    let note: string | undefined;
    try {
      host.saveConfig({ features: { [id]: on } });
    } catch (error) {
      note = `저장하지 못했습니다: ${messageOf(error)}`;
    }
    this.#refreshFeatures(host);
    const row = this.#state.features?.find((feature) => feature.id === id);
    const waits = row?.restart === true && row.running !== row.on;
    this.#patchSettings((settings) => ({ ...settings, note: note ?? (waits ? '저장했습니다 · 스튜디오를 다시 띄우면 적용됩니다(jangseung stop 뒤 jangseung)' : '저장했습니다 · 바로 적용') }));
  }

  async #loadSettings(host: SettingsHost): Promise<void> {
    const [accounts, rules] = await Promise.all([
      host.client.accounts().then(
        (list) => ({ list }),
        (error: unknown) => ({ list: [] as DeskAccount[], error: messageOf(error) }),
      ),
      host.client.rules().then(
        (view) => ({ view }),
        (error: unknown) => ({ view: undefined, error: messageOf(error) }),
      ),
    ]);
    if (!('error' in accounts)) this.#setAccounts(accounts.list);
    this.#patchSettings((settings) => ({
      ...settings,
      loading: false,
      accounts: accounts.list.map((account): SettingsAccount => ({ ...account, checking: true })),
      ...('error' in accounts && accounts.error ? { accountsError: accounts.error } : {}),
      backends: rules.view?.allowed ?? [],
      ...(rules.view?.rules ? { rules: rules.view.rules } : {}),
      ...(rules.view?.defaultBackend ? { defaultBackend: rules.view.defaultBackend } : {}),
      ...('error' in rules && rules.error ? { rulesError: `규칙을 받지 못했습니다: ${rules.error}` } : rules.view?.error ? { rulesError: `저장한 규칙을 쓰지 못합니다: ${rules.view.error}` } : {}),
    }));
    // 로그인 상태는 CLI를 띄워 재서 느리다. 계정마다 따로 묻는다
    for (const account of accounts.list) void this.#checkStatus(host, account.id);
  }

  async #checkStatus(host: SettingsHost, id: string): Promise<void> {
    try {
      const status = await host.client.accountStatus(id);
      this.#patchSettings((settings) => ({ ...settings, accounts: settings.accounts.map((account) => (account.id === id ? { ...account, status, checking: false, statusError: undefined } : account)) }));
    } catch (error) {
      this.#patchSettings((settings) => ({ ...settings, accounts: settings.accounts.map((account) => (account.id === id ? { ...account, checking: false, statusError: messageOf(error) } : account)) }));
    }
  }

  /** 계정 목록을 다시 받아 설정 화면과 카드 그림에 쓴다. select를 주면 그 계정을 고른다. 이미 잰 로그인 상태는 남긴다 */
  async #reloadAccounts(host: SettingsHost, select?: string): Promise<void> {
    const list = await host.client.accounts();
    this.#setAccounts(list);
    this.#patchSettings((settings) => {
      const known = new Map(settings.accounts.map((account) => [account.id, account]));
      const accounts = list.map((account): SettingsAccount => {
        const before = known.get(account.id);
        return { ...account, ...(before?.status ? { status: before.status } : {}), ...(before?.checking ? { checking: true } : {}) };
      });
      const index = select === undefined ? -1 : accounts.findIndex((account) => account.id === select);
      const row = settings.tab === 'accounts' ? (index >= 0 ? index : Math.min(settings.row, Math.max(0, accounts.length - 1))) : settings.row;
      return { ...settings, accounts, row, accountsError: undefined };
    });
  }

  /** 카드 그림에 쓰는 계정이 바뀌었다: 그림 폴더·계정 그림에서 단 카드 그림을 지워 다시 단다 */
  #setAccounts(list: DeskAccount[]): void {
    const changed = JSON.stringify(list.map((account) => [account.id, account.sprite ?? ''])) !== JSON.stringify(this.#accounts.map((account) => [account.id, account.sprite ?? '']));
    this.#accounts = list;
    if (!changed) return;
    // 사용량 화면의 계정 그림(#889)도 새 계정 목록을 따른다(다음 사용량 읽기를 기다리지 않는다)
    const usage = this.#state.usage;
    if (usage) {
      const accounts = usage.accounts.map((entry) => {
        const account = list.find((candidate) => candidate.id === entry.id);
        if (!account) return entry;
        const { sprite: _old, ...rest } = entry;
        return account.sprite ? { ...rest, sprite: account.sprite } : rest;
      });
      this.#state = { ...this.#state, usage: { ...usage, accounts } };
    }
    const sprites = { ...(this.#state.sprites ?? {}) };
    for (const id of this.#assignedSprites) delete sprites[id];
    this.#assignedSprites.clear();
    this.#state = { ...this.#state, sprites };
    this.#scheduleRender();
  }

  async #settingsEffect(effect: SettingsEffect): Promise<void> {
    const host = this.#settingsHost;
    if (!host) return;
    const note = (text: string) => this.#patchSettings((settings) => ({ ...settings, note: text }));
    try {
      switch (effect.type) {
        case 'close':
          this.#stopLoginPoll();
          return;
        case 'account-add': {
          const account = await host.client.addAccount({ name: effect.name, backend: effect.backend, configDir: effect.configDir });
          await this.#reloadAccounts(host, account.id);
          note(`${account.name} 계정을 더했습니다. l로 로그인합니다`);
          void this.#checkStatus(host, account.id);
          return;
        }
        case 'account-update': {
          await host.client.updateAccount(effect.id, { ...(effect.name !== undefined ? { name: effect.name } : {}), ...(effect.sprite !== undefined ? { sprite: effect.sprite } : {}) });
          await this.#reloadAccounts(host, effect.id);
          note(effect.name !== undefined ? `이름을 바꿨습니다: ${effect.name}` : effect.sprite ? `그림을 바꿨습니다: ${effect.sprite}` : '그림을 지웠습니다(세션마다 무작위)');
          return;
        }
        case 'account-remove':
          await host.client.removeAccount(effect.id);
          await this.#reloadAccounts(host);
          note('목록에서 뺐습니다(설정 폴더는 그대로입니다)');
          return;
        case 'account-status':
          await this.#checkStatus(host, effect.id);
          return;
        case 'login-start': {
          const started = await host.client.startLogin(effect.id);
          if (!started.spawnable || !started.progress) {
            this.#patchSettings((settings) => (settings.login?.accountId === effect.id ? { ...settings, login: { ...settings.login, state: 'manual', ...(started.command ? { command: started.command } : {}), ...(started.note ? { note: started.note } : {}) } } : settings));
            return;
          }
          this.#applyLogin(host, effect.id, started.progress);
          if (started.progress.state === 'running') this.#startLoginPoll(host, effect.id);
          return;
        }
        case 'login-cancel':
          this.#applyLogin(host, effect.id, await host.client.cancelLogin(effect.id));
          return;
        case 'open-url':
          if (!browsable(effect.url)) {
            note('http·https 주소만 브라우저로 엽니다');
            return;
          }
          host.openUrl(effect.url);
          note('브라우저로 열었습니다');
          return;
        case 'rules-save': {
          const rules = await host.client.saveRules(effect.rules).catch((error: unknown) => {
            const text = `저장하지 못했습니다: ${messageOf(error)}`;
            this.#patchSettings((settings) => ({ ...settings, rulesError: text, note: text }));
            return undefined;
          });
          if (rules) this.#patchSettings((settings) => ({ ...settings, rules, rulesDirty: false, rulesError: undefined, note: '규칙을 저장했습니다' }));
          return;
        }
        case 'rules-reload': {
          const view = await host.client.rules();
          this.#patchSettings((settings) => ({
            ...settings,
            ...(view.rules ? { rules: view.rules } : {}),
            backends: view.allowed,
            defaultBackend: view.defaultBackend,
            rulesDirty: false,
            rulesError: view.error ? `저장한 규칙을 쓰지 못합니다: ${view.error}` : undefined,
            note: '저장한 규칙을 다시 읽었습니다',
          }));
          return;
        }
        case 'preview': {
          const result = await host.client.preview(effect.text).then(previewLine, (error: unknown) => `묻지 못했습니다: ${messageOf(error)}`);
          this.#patchSettings((settings) => (settings.preview?.text === effect.text ? { ...settings, preview: { text: effect.text, result } } : settings));
          return;
        }
        case 'config':
          this.#saveConfig(host, effect.config);
          return;
        case 'feature':
          this.#saveFeature(host, effect.id, effect.on);
          return;
        case 'phone-load':
          await this.#phoneLoad(host);
          return;
        case 'phone-toggle': {
          try {
            const view = await host.client.setPhoneEnabled(effect.enabled);
            this.#patchSettings((settings) => ({ ...settings, phone: { view, loading: false }, note: view.enabled ? `휴대폰 연결을 켰습니다: ${view.addresses.join(' · ')}` : '휴대폰 연결을 껐습니다. 열린 연결을 모두 닫았습니다' }));
          } catch (error) {
            this.#patchSettings((settings) => ({ ...settings, phone: { ...settings.phone, loading: false }, note: `바꾸지 못했습니다: ${messageOf(error)}` }));
          }
          return;
        }
        case 'phone-pair': {
          const before = this.#state.settings?.phone?.view?.devices.length ?? 0;
          const pairing = await host.client.phonePairing();
          this.#patchSettings((settings) => ({ ...settings, note: undefined, phone: { ...settings.phone, pairing: { ...pairing, lines: qrLines(pairing.payload) } } }));
          this.#startPhonePoll(host, before);
          return;
        }
        case 'phone-pair-cancel':
          this.#stopPhonePoll();
          await host.client.cancelPhonePairing().catch(() => undefined);
          await this.#phoneLoad(host);
          return;
        case 'phone-revoke':
          await host.client.revokePhone(effect.id);
          await this.#phoneLoad(host);
          note('기기를 끊었습니다. 열린 연결을 닫았습니다');
          return;
        case 'sprite-preview': {
          let preview: NonNullable<SettingsState['previewSprite']>;
          try {
            preview = { file: effect.file, sprite: host.readSprite(effect.file) };
          } catch (error) {
            preview = { file: effect.file, error: messageOf(error) };
          }
          this.#patchSettings((settings) => (settings.picker ? { ...settings, previewSprite: preview } : settings));
          return;
        }
      }
    } catch (error) {
      note(messageOf(error));
    }
  }

  /** desk.json에 쓰고, 바로 적용할 수 있는 것(팔레트·앞글쇠)은 바로 적용한다 */
  #saveConfig(host: SettingsHost, patch: DeskConfig): void {
    try {
      host.saveConfig(patch);
    } catch (error) {
      let config: DeskConfig = {};
      try {
        config = host.loadConfig();
      } catch {
        // 읽지도 못하면 기본값으로 보인다
      }
      this.#patchSettings((settings) => ({ ...settings, config, note: `저장하지 못했습니다: ${messageOf(error)}` }));
      return;
    }
    let live = false;
    if (patch.theme) {
      this.#state = { ...this.#state, theme: { name: patch.theme, depth: this.#truecolor ? 'truecolor' : '256' } };
      this.#prevFrame = [];
      live = true;
    }
    if (patch.prefix) {
      this.#state = { ...this.#state, prefixKey: patch.prefix.key, prefixLabel: patch.prefix.label };
      live = true;
    }
    if (patch.prefixAscii !== undefined) {
      this.#prefixAscii = patch.prefixAscii;
      if (patch.prefixAscii) void this.#startInputSource();
      else this.#stopInputSource();
      live = true;
    }
    if (patch.notifyDone !== undefined) {
      this.#notifyDone = patch.notifyDone;
      live = true;
    }
    if (patch.notifyInput !== undefined) {
      this.#notifyInput = patch.notifyInput;
      live = true;
    }
    this.#patchSettings((settings) => ({ ...settings, note: live ? '저장했습니다 · 바로 적용' : '저장했습니다 · desk를 다시 열면 적용됩니다' }));
  }

  #applyLogin(host: SettingsHost, id: string, progress: DeskLoginProgress): void {
    this.#patchSettings((settings) => {
      const login = settings.login?.accountId === id
        ? {
            ...settings.login,
            state: progress.state,
            lines: progress.lines,
            ...(progress.url ? { url: progress.url } : {}),
            ...(progress.code ? { code: progress.code } : {}),
            ...(progress.error ? { error: progress.error } : {}),
            ...(progress.status ? { connected: progress.status.connected, ...(progress.status.reason ? { reason: progress.status.reason } : {}) } : {}),
          }
        : settings.login;
      const accounts = progress.status ? settings.accounts.map((account) => (account.id === id ? { ...account, status: progress.status, checking: false } : account)) : settings.accounts;
      return { ...settings, accounts, ...(login ? { login } : {}) };
    });
    if (progress.state !== 'running') {
      this.#stopLoginPoll();
      // 끝났는데 다시 잰 상태가 없으면 한 번 묻는다
      if (!progress.status) void this.#checkStatus(host, id);
    }
  }

  #startLoginPoll(host: SettingsHost, id: string): void {
    this.#stopLoginPoll();
    this.#loginTimer = setInterval(() => {
      if (!this.#state.settings || this.#restored) {
        this.#stopLoginPoll();
        return;
      }
      if (this.#loginPolling) return;
      this.#loginPolling = true;
      host.client
        .loginProgress(id)
        .then((progress) => this.#applyLogin(host, id, progress))
        .catch((error: unknown) => this.#patchSettings((settings) => ({ ...settings, note: `로그인 진행을 묻지 못했습니다: ${messageOf(error)}` })))
        .finally(() => {
          this.#loginPolling = false;
        });
    }, LOGIN_POLL_MS);
  }

  async #phoneLoad(host: SettingsHost): Promise<void> {
    try {
      const view = await host.client.phone();
      this.#patchSettings((settings) => ({ ...settings, phone: { ...settings.phone, view, loading: false, error: undefined } }));
    } catch (error) {
      this.#patchSettings((settings) => ({ ...settings, phone: { ...settings.phone, loading: false, error: `휴대폰 연결 상태를 받지 못했습니다: ${messageOf(error)}` } }));
    }
  }

  /** QR을 보이는 동안 2초마다 상태를 묻는다. 기기가 더해지면 연결된 것이고, 코드가 사라지면(만료·소진) QR을 거둔다 */
  #startPhonePoll(host: SettingsHost, before: number): void {
    this.#stopPhonePoll();
    this.#phoneTimer = setInterval(() => {
      if (!this.#state.settings?.phone?.pairing || this.#restored) {
        this.#stopPhonePoll();
        return;
      }
      host.client
        .phone()
        .then((view) => {
          const done = view.devices.length > before;
          this.#patchSettings((settings) => {
            if (!settings.phone?.pairing) return settings;
            if (!done && view.pairing) return { ...settings, phone: { ...settings.phone, view } };
            return { ...settings, phone: { ...settings.phone, view, pairing: undefined }, note: done ? '휴대폰이 연결됐습니다' : '짝 코드 시간이 지났습니다. n으로 다시 만드세요' };
          });
          if (done || !view.pairing) this.#stopPhonePoll();
        })
        .catch(() => undefined);
    }, 2000);
  }

  #stopPhonePoll(): void {
    clearInterval(this.#phoneTimer);
    this.#phoneTimer = undefined;
  }

  #stopLoginPoll(): void {
    clearInterval(this.#loginTimer);
    this.#loginTimer = undefined;
  }

  /** 세션 멈추기·이어서 작업(#864). 이어서 작업한 세션은 켜진 뒤 칸을 다시 연다(#poll) */
  async #sessionAction(action: SessionAction, id: string): Promise<void> {
    const title = this.#state.items.find((entry) => entry.id === id)?.title ?? id;
    try {
      if (action === 'stop') {
        await this.#client.stop(id);
        this.#say(`세션을 멈췄습니다: ${title} (Ctrl-b r로 이어서 작업합니다)`);
      } else if (action === 'retry') {
        // 켜지 못한 세션을 다시 켠다(#943). 켜는 데 몇 분 걸릴 수 있어 먼저 알리고, 끝나면 결과를 알린다
        if (this.#visible().includes(id)) this.#notes.set(id, '샌드박스를 다시 켜는 중');
        this.#say(`샌드박스를 다시 켭니다: ${title} · 칸의 CLI는 그대로입니다`);
        try {
          await this.#call('boot')(id);
          this.#notes.delete(id);
          this.#say(`샌드박스를 켰습니다: ${title}`);
        } catch (error) {
          this.#notes.set(id, `다시 켜지 못했습니다 · Ctrl-b r 다시 켜기 · ${oneLineReason(messageOf(error))}`);
          throw error;
        }
      } else {
        await this.#client.resume(id);
        this.#resuming.add(id);
        if (this.#visible().includes(id)) this.#notes.set(id, '이어서 작업하는 중');
        this.#say(`이어서 작업을 시작했습니다: ${title} · 켜지면 칸을 다시 엽니다`);
      }
      void this.#poll();
    } catch (error) {
      this.#say(`${action === 'stop' ? '멈추지' : action === 'retry' ? '샌드박스를 다시 켜지' : '이어서 작업하지'} 못했습니다: ${messageOf(error)}`);
    }
  }

  async #rename(id: string, label: string): Promise<void> {
    try {
      await this.#client.rename(id, label);
      this.#say(label ? `이름을 바꿨습니다: ${label}` : '이름을 지웠습니다(제목은 마지막 요청입니다)');
      void this.#poll();
    } catch (error) {
      this.#say(`이름을 바꾸지 못했습니다: ${messageOf(error)}`);
    }
  }

  /**
   * 같은 계정으로 둘 이상이 동시에 도는데 5시간·주간 한도가 문턱을 넘으면 아래 줄에 알린다(#1742). 막지 않고 알리기만 한다.
   * 같은 창(초기화 시각이 같은 동안)은 한 번만 알린다. 사용량을 읽지 못한 계정은 알리지 않는다. 벨을 울리면 `알림` 줄과 같이 낸다
   */
  #concurrentMessage(items: readonly DeskItem[], accounts: readonly DeskAccountLimits[]): { message?: string } {
    const at = Date.now();
    const fresh = freshConcurrentNotices(this.#concurrentSeen, concurrentUsage(items, accounts, at), at);
    if (fresh.length === 0) return {};
    if (this.#notify) this.#io.write('\x07');
    return { message: `알림: ${fresh.map((notice) => concurrentUsageText({ running: notice.running.length, usedPercent: notice.usedPercent, window: notice.window })).join(' / ')}` };
  }

  /**
   * 목록이 바뀐 것을 알린다(#864): 사람이 손댈 상태(권한·답·승인), 게이트 판정, 작업이 끝남.
   * 사이드바에 표시를 붙이고(본 뒤 지운다) 아래 줄에 알린다. 알림을 켰으면 벨을 울리고, 보고 있는 칸이 아닌 세션은 OS 알림(OSC 9)도 낸다
   */
  #announce(items: readonly DeskItem[]): void {
    const notices: Array<{ id: string; text: string; kind: 'input' | 'gate' | 'done'; settled: boolean; quiet?: boolean }> = [];
    const at = Date.now();
    for (const item of items) {
      const now = statusOf(item);
      const before = this.#last.get(item.id);
      this.#last.set(item.id, now);
      if (!before) continue;
      const what = changeOf(before, now);
      if (!what) continue;
      // 같은 세션의 같은 알림은 잠시 다시 내지 않는다(#956)
      const last = this.#noticed.get(item.id);
      if (last && last.what === what && at - last.at < NOTICE_REPEAT_MS) continue;
      this.#noticed.set(item.id, { what, at });
      const kind = WAITING.includes(what) ? 'input' : what === '끝남' ? 'done' : 'gate';
      // 끝과 통과를 연달아 알리지 않는다(#959). 표시(안 본 끝남·!)는 붙이고 소리와 알림만 뺀다. 실패 판정은 늘 알린다
      const quiet = Boolean(last && at - last.at < NOTICE_REPEAT_MS && repeatsEnd(last.what, what));
      notices.push({ id: item.id, text: `${backendLabel(item.backend)} · ${item.title} · ${what}`, kind, settled: SETTLED.includes(now.status), ...(quiet ? { quiet } : {}) });
    }
    if (notices.length === 0) return;
    // 지금 보고 있는 칸의 세션은 표시도 소리도 내지 않는다(#922). 아래 줄 알림은 낸다
    const away = notices.filter((notice) => !this.#seeing(notice.id));
    const flagged = new Set(this.#state.flagged ?? []);
    const unseenDone = new Set(this.#state.unseenDone ?? []);
    for (const notice of away) {
      flagged.add(notice.id);
      // 검증 판정으로 끝을 알린 세션(#956: "끝남"을 따로 내지 않는다)도 끝났지만 아직 안 본 세션이다
      if (notice.kind === 'done' || (notice.kind === 'gate' && notice.settled)) unseenDone.add(notice.id);
    }
    const told = notices.filter((notice) => !notice.quiet);
    this.#state = { ...this.#state, flagged: [...flagged], unseenDone: [...unseenDone], ...(told.length ? { message: `알림: ${told.map((notice) => notice.text).join(' / ')}` } : {}) };
    if (away.length) this.#saveLayout();
    if (!this.#notify) return;
    const loud = away.filter((notice) => !notice.quiet && (notice.kind === 'done' ? this.#notifyDone : notice.kind === 'input' ? this.#notifyInput : true));
    if (loud.length === 0) return;
    let out = '\x07';
    for (const notice of loud.slice(0, MAX_OS_NOTICES)) out += `\x1b]9;${oscText(`jangseung: ${notice.text}`)}\x07`;
    this.#io.write(out);
  }

  /**
   * 마우스(#874). 사이드바를 누르면 그 세션을 고르고(고른 세션을 한 번 더 누르면 연다), 칸을 누르면 그 칸을 고른다.
   * 휠은 그 칸의 복사 모드로 지난 출력을 올려 본다. 안쪽 CLI가 마우스를 켰으면 고른 칸 안의 마우스는 칸 좌표로 바꿔 CLI에 넘긴다
   */
  #mouse(event: Extract<Effect, { type: 'mouse' }>): void {
    if (!this.#mouseOn) return;
    const { button, x, y, release } = event;
    const wheel = (button & 64) !== 0 ? ((button & 1) === 0 ? -1 : 1) : 0;
    const press = !release && (button & 32) === 0;
    const motion = !wheel && !release && (button & 32) !== 0;
    if (this.#lineDrag) {
      if (!wheel && (motion || release)) {
        this.#dragLine(x, y);
        if (release) this.#endLineDrag();
        this.#scheduleRender();
        return;
      }
      // 놓음 없이 다음 누름이나 휠이 왔다
      this.#endLineDrag();
    }
    // 끌고 있는 선택의 움직임·놓음은 어디서 와도(사이드바 위여도) 그 칸 안으로 맞춰 이어 간다
    if (this.#drag && (motion || (release && !wheel))) {
      this.#dragTo(x, y, release);
      return;
    }
    if (!wheel && this.#tabMouse(x, y, press, release)) return;
    if (press && !wheel) this.#clearSelection();
    const size = this.#size();
    const side = sidebarView(this.#state, size);
    if (!this.#state.sidebarHidden && x < side.rect.w && y >= side.rect.y && y < side.rect.y + side.rect.h) {
      if (!press) return;
      const sessions = deskSessions(this.#state.items);
      if (wheel) {
        // 사이드바에 보이는 세션 줄만 지난다(접힌 지난 세션은 건너뛴다, #1980)
        const state = this.#state;
        const pinned = new Set(state.slots.filter((id, slot): id is string => id !== undefined && slot < state.layout));
        const view = { pinned, kept: new Set([...(state.flagged ?? []), ...(state.unseenDone ?? [])]), now: Date.now() };
        const lines = sideTargets(state.items, state.selected, sideFoldOf(state), view).filter((target) => target.agent === undefined && target.past === undefined).map((target) => target.index);
        const next = wheel > 0 ? lines.find((index) => index > state.selected) : lines.findLast((index) => index < state.selected);
        this.#state = { ...state, selected: next ?? state.selected, sideAgent: undefined, sidePastAt: undefined };
      } else {
        const row = side.rows[side.offset + (y - side.rect.y)];
        if (row?.action === 'folder') {
          // "+ 폴더 열기" 줄(#916): Ctrl-b a와 같다
          this.#take(handleInput({ ...this.#state, prefix: true }, 'a'));
          return;
        }
        const space = row?.space === undefined ? undefined : deskSpaces(this.#state.items).find((entry) => entry.name === row.space);
        if (space) {
          // 스페이스를 누르면 그 스페이스 화면(카드)을 연다
          this.#state = { ...this.#state, selected: space.sessions.includes(this.#state.selected) ? this.#state.selected : space.sessions[0]!, view: 'space' };
          this.#clearSeen();
          this.#scheduleRender();
          return;
        }
        if (row?.past !== undefined) {
          // 지난 세션 줄은 누르면 펴고 접는다(#1980)
          this.#state = setSidePast(this.#state, row.past, !this.#state.sidePastOpen?.includes(row.past));
          this.#clearSeen();
          this.#scheduleRender();
          return;
        }
        if (row?.item === undefined) return;
        if (row.item === this.#state.selected && row.agent === sideAgentOf(this.#state) && sidePastOf(this.#state) === undefined) {
          // 고른 줄을 한 번 더 누르면 Ctrl-b Enter와 같다(서브에이전트 줄이면 그 활동 기록)
          this.#take(handleInput({ ...this.#state, prefix: true }, '\r'));
          return;
        }
        // 고르기만 한다. 이어서 Enter를 누르면 연다(Ctrl-b ↑↓로 고를 때와 같다)
        const picked = row.agent !== undefined ? sessions[row.item] : undefined;
        this.#state = { ...this.#state, selected: row.item, sideAgent: picked && row.agent !== undefined ? { session: picked.id, agent: row.agent } : undefined, sidePastAt: undefined, prefix: true, browsing: true, message: BROWSING };
      }
      this.#clearSeen();
      this.#scheduleRender();
      return;
    }
    if (this.#state.view === 'usage') {
      if (!press) return;
      const count = this.#state.usage?.accounts.length ?? 0;
      const current = this.#state.usageSelected ?? 0;
      if (wheel) this.#state = { ...this.#state, usageSelected: Math.max(0, Math.min(count - 1, current + wheel)) };
      else {
        const card = usageScreen(this.#state, spaceRect(this.#state, size)).cards.find(({ rect }) => x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h);
        if (!card) return;
        this.#state = { ...this.#state, usageSelected: card.index };
      }
      this.#scheduleRender();
      return;
    }
    if (this.#state.view === 'space') {
      if (!press) return;
      const sessions = deskSessions(this.#state.items);
      if (wheel) this.#state = { ...this.#state, selected: Math.max(0, Math.min(sessions.length - 1, this.#state.selected + wheel)) };
      else {
        const card = spaceScreen(this.#state, spaceRect(this.#state, size)).cards.find(({ rect }) => x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h);
        if (!card) return;
        // 고른 카드를 한 번 더 누르면 고른 칸에 연다(Enter와 같다)
        if (card.index === this.#state.selected) {
          this.#take(handleInput({ ...this.#state, prefix: true }, '\r'));
          return;
        }
        this.#state = { ...this.#state, selected: card.index };
      }
      this.#clearSeen();
      this.#scheduleRender();
      return;
    }
    const placed = placePanes(size.cols, size.rows, this.#state).panes.find(({ rect }) => x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h);
    if (!placed) {
      // 칸 사이의 선을 왼쪽 단추로 누르면 끌기를 시작한다. 본문을 덮은 화면에서는 선이 보이지 않는다
      if (!press || wheel || (button & 3) !== 0 || !paneScreen(this.#state)) return;
      const spot = splitSpots(this.#state).find(({ line }) => (line.dir === 'v' ? x === line.x && y >= line.y && y < line.y + line.len : y === line.y && x >= line.x && x < line.x + line.len));
      if (spot) this.#lineDrag = { tab: this.#state.tab, path: spot.path, layout: this.#state.layout, moved: false };
      return;
    }
    const { slot, rect } = placed;
    const id = this.#state.slots[slot];
    const pane = id ? this.#panes.get(id) : undefined;
    const modes = pane?.modes();
    if (id && pane && modes?.mouse && !pane.inCopy && slot === this.#state.focus && y > rect.y) {
      // 움직임은 CLI가 움직임 추적(1002·1003)을 켰을 때만 넘긴다. vt200만 켠 CLI는 움직임을 기대하지 않는다
      if (motion && !modes.mouseMotion) return;
      // 칸 몸의 첫 줄은 칸 머리 다음 줄이다. 좌표는 1부터
      const column = x - rect.x + 1;
      const line = y - rect.y;
      const data = modes.sgrMouse ? `\x1b[<${button};${column};${line}${release ? 'm' : 'M'}` : x10Mouse(release ? 3 : button, column, line);
      if (data) this.#send(id, data);
      return;
    }
    if (!press) return;
    if (slot !== this.#state.focus) {
      // 다른 칸을 고르면 앞 칸의 복사 모드는 닫는다(복사 모드는 고른 칸의 것이다)
      if (this.#state.copy) this.#endCopy();
      this.#state = { ...this.#state, focus: slot };
    }
    if (wheel && id && isPinId(id)) {
      // 활동 기록 칸(#1411): 휠로 굴린다(위로 굴리면 지난 기록)
      const pin = this.#state.pins?.[id];
      if (pin) this.#state = { ...this.#state, pins: { ...this.#state.pins, [id]: scrollPin(pin, -wheel * WHEEL_LINES) } };
    } else if (wheel && id && pane) this.#wheel(id, pane, wheel);
    // 왼쪽 단추: CLI가 마우스를 요청하지 않은 칸의 몸에서는 글을 고른다(칸 머리와 복사 모드는 제외)
    else if (this.#copyOnSelect && id && pane && !modes?.mouse && !pane.inCopy && y > rect.y && (button & 67) === 0) this.#beginSelect(slot, id, pane, rect, x, y);
    this.#clearSeen();
    this.#scheduleRender();
  }

  /**
   * 「+ 탭」과 탭 줄의 마우스(ADR-375). 고르지 않은 탭은 누르면 가고, 다른 탭 위에서 놓으면 옮긴다. 고른 탭을 한 번 더 누르면 이름 붙이기, [x]는 닫기다.
   * 여기서 받았으면 true
   */
  #tabMouse(x: number, y: number, press: boolean, release: boolean): boolean {
    const pressed = this.#tabPress;
    if (release) this.#tabPress = undefined;
    const state = this.#state;
    if (!paneScreen(state)) return false;
    const { cols, rows } = this.#size();
    const plus = y === 0 ? plusTabRect(state, { cols, rows }) : undefined;
    if (plus && x >= plus.x) {
      if (press) this.#tabCommand('T');
      return true;
    }
    const x0 = state.sidebarHidden ? 0 : placePanes(cols, rows, state).sidebar.w + 1;
    const onBar = tabBarShown(state) && y === 1 && x >= x0;
    const bar = onBar ? tabBarLayout(state, x0, cols - x0) : undefined;
    const spot = bar?.spots.find((entry) => x >= entry.x && x < entry.x + entry.width);
    if (release && pressed) {
      // 누를 때의 그 탭 범위 안에서 뗐으면 누르기다. 누른 순간 고른 탭이 바뀌어 줄이 다시 놓이면 그 자리에 다른 탭이 올 수 있다
      const moved = y !== pressed.y || x < pressed.from || x >= pressed.to;
      if (moved && spot && spot.id !== pressed.id) {
        this.#state = dropTab(this.#state, pressed.id, spot.id);
        this.#saveLayout();
      } else if (pressed.wasCurrent && (!moved || spot?.id === pressed.id)) this.#tabCommand('N');
      this.#scheduleRender();
      return true;
    }
    if (!bar) return false;
    if (!press) return true;
    this.#clearSelection();
    const arrow = bar.before?.x === x ? bar.before.id : bar.after?.x === x ? bar.after.id : undefined;
    if (spot?.close !== undefined && x >= spot.close && x < spot.close + CLOSE_TAB.length) {
      this.#tabCommand('X');
      return true;
    }
    const target = arrow ?? spot?.id;
    if (!target) return true;
    if (spot) this.#tabPress = { id: target, y, from: spot.x, to: spot.x + spot.width, wasCurrent: target === state.tab };
    if (target !== state.tab) this.#take({ state: showTab(state, target), effects: [{ type: 'layout' }] });
    return true;
  }

  /**
   * 마우스가 시키는 탭의 일. 키를 흘려 넣지 않고 바로 한다: 복사 모드나 입력 줄이 키를 가져가면 앞글쇠가 켜진 채 남아
   * 다음에 친 글자가 명령이 된다. 복사 모드는 끝낸다
   */
  #tabCommand(key: 'T' | 'N' | 'X'): void {
    for (const pane of this.#panes.values()) if (pane.inCopy) pane.exitCopy();
    this.#take(tabCommand(this.#state, key));
  }

  /** 탭 닫기. 무언가 열려 있으면 한 번 묻는다. 세션과 CLI는 계속 돌고 셸은 끝난다 */
  #closeTab(id: string, confirmed: boolean): void {
    const found = allPanes(this.#state).find((entry) => entry.tab.id === id);
    if (!found) return;
    const open = found.panes.slots.filter((slot): slot is string => slot !== undefined);
    const number = spaceTabs(this.#state, found.tab.space).findIndex((tab) => tab.id === id) + 1;
    // 긴 이름이 물음의 「y 닫기」를 화면 밖으로 밀지 않게 탭 줄과 같은 폭에서 자른다
    const name = `${number}${found.tab.name ? ` ${clipWords(found.tab.name, TAB_NAME_WIDTH)}` : ''}`;
    if (!confirmed && open.length > 0) {
      const live = open.filter((slot) => isShellId(slot) && !this.#shells.get(slot)?.ended).length;
      this.#state = { ...this.#state, confirm: { action: 'tab', id, title: `‹${name}› 탭을 닫을까요?${live ? ` 셸 ${live}개가 끝납니다.` : ''}` } };
      return;
    }
    this.#state = prunePins({ ...closeTab(this.#state, id), message: `‹${name}› 탭을 닫았습니다` });
    this.#tabSeen.delete(id);
    this.#slotsChanged();
    this.#saveLayout();
  }

  /** 끄는 선을 마우스 자리로 옮긴다. 누른 뒤 탭이나 칸 수가 바뀌었으면 옮기지 않는다 */
  #dragLine(x: number, y: number): void {
    const drag = this.#lineDrag!;
    if (drag.tab !== this.#state.tab || drag.layout !== this.#state.layout) return;
    const spot = splitSpots(this.#state).find((entry) => entry.path.join() === drag.path.join());
    if (!spot) return;
    const { state, blocked } = moveDivider(this.#state, drag.path, (spot.dir === 'row' ? x : y) - spot.start);
    if (blocked) this.#state = { ...this.#state, message: AT_LIMIT };
    if (state.grid === this.#state.grid) return;
    drag.moved = true;
    this.#state = { ...this.#state, grid: state.grid };
    this.#prevFrame = [];
    this.#ensurePanes();
  }

  /** 선 끌기를 끝낸다. 옮겼으면 크기를 한 번 알리고 저장한다 */
  #endLineDrag(): void {
    const drag = this.#lineDrag;
    this.#lineDrag = undefined;
    if (!drag) return;
    // 옮기지 않았어도 맞춘다: 끄는 동안 터미널 크기가 바뀌었으면 그 알림이 미뤄져 있다
    this.#syncPanes();
    if (drag.moved) this.#saveLayout();
  }

  /** 칸 몸에서 왼쪽 단추를 눌렀다: 같은 칸을 400ms 안에 다시 누르면 단어를 골라 복사하고, 아니면 끌기를 시작한다 */
  #beginSelect(slot: number, id: string, pane: PaneTerminal, rect: { x: number; y: number }, x: number, y: number): void {
    const col = x - rect.x;
    const row = y - rect.y - 1;
    const now = Date.now();
    const last = this.#lastPress;
    if (last && last.slot === slot && last.id === id && now - last.at <= DOUBLE_PRESS_MS) {
      this.#lastPress = undefined;
      if (pane.selectWord(col, row)) {
        this.#selectedId = id;
        this.#finishSelect(pane);
      }
      return;
    }
    this.#lastPress = { slot, id, at: now };
    pane.selectBegin(col, row);
    this.#selectedId = id;
    this.#drag = { id, rect };
  }

  /** 끄는 동안 고른 끝을 옮긴다. 놓으면 고른 글을 복사한다 */
  #dragTo(x: number, y: number, release: boolean): void {
    const drag = this.#drag!;
    const pane = this.#panes.get(drag.id);
    if (release) this.#drag = undefined;
    if (!pane || pane.inCopy) {
      this.#drag = undefined;
      return;
    }
    pane.selectTo(x - drag.rect.x, y - drag.rect.y - 1);
    if (release) this.#finishSelect(pane);
    this.#scheduleRender();
  }

  /** 고른 글을 밖 터미널의 클립보드로 보낸다(복사 모드의 yank와 같은 OSC 52). 고른 것이 없으면 아무것도 하지 않는다 */
  #finishSelect(pane: PaneTerminal): void {
    const text = pane.selectedText();
    if (!pane.hasSelection || !text) {
      pane.clearSelection();
      return;
    }
    this.#io.write(`\x1b]52;c;${Buffer.from(text).toString('base64')}\x07`);
    this.#state = { ...this.#state, message: `${[...text].length}자를 클립보드에 복사했습니다` };
  }

  /** 고른 글의 반전과 끌기를 푼다 */
  #clearSelection(): void {
    this.#drag = undefined;
    if (this.#selectedId === undefined) return;
    this.#panes.get(this.#selectedId)?.clearSelection();
    this.#selectedId = undefined;
    this.#prevFrame = [];
    this.#scheduleRender();
  }

  /** 휠로 지난 출력을 본다: 위로 굴리면 복사 모드로 들어가 올라가고, 맨 아래까지 내리면 나온다 */
  #wheel(id: string, pane: PaneTerminal, direction: 1 | -1): void {
    if (!pane.inCopy) {
      if (direction > 0) return;
      this.#copy(id, 'enter');
      this.#state = { ...this.#state, copy: {}, prefix: false, browsing: false };
    }
    pane.copyMove(direction * WHEEL_LINES);
    const status = pane.copyStatus();
    if (direction > 0 && status.line >= status.total) this.#endCopy();
    this.#prevFrame = [];
  }

  #endCopy(): void {
    const id = this.#focused();
    if (id) this.#panes.get(id)?.exitCopy();
    this.#state = { ...this.#state, copy: undefined };
    this.#prevFrame = [];
  }

  /** 복사 모드 조작. 보는 자리와 고른 범위는 칸 해석기가 든다 */
  #copy(id: string, action: Extract<Effect, { type: 'copy' }>['action'], text?: string): void {
    const pane = this.#panes.get(id);
    if (!pane) {
      this.#state = { ...this.#state, copy: undefined, message: '이 칸은 아직 출력을 받지 않았습니다' };
      return;
    }
    switch (action) {
      case 'enter':
        pane.enterCopy();
        break;
      case 'up':
        pane.copyMove(-1);
        break;
      case 'down':
        pane.copyMove(1);
        break;
      case 'pageUp':
        pane.copyPage(-1);
        break;
      case 'pageDown':
        pane.copyPage(1);
        break;
      case 'top':
        pane.copyTop();
        break;
      case 'bottom':
        pane.copyBottom();
        break;
      case 'mark':
        pane.copyMark();
        break;
      case 'search':
      case 'next':
        if (!pane.copySearch(action === 'search' ? text : undefined)) this.#state = { ...this.#state, message: '위쪽에서 찾지 못했습니다' };
        break;
      case 'yank': {
        const copied = pane.copyYank();
        pane.exitCopy();
        // 밖 터미널의 클립보드에 넣는다(OSC 52). 받지 않는 터미널도 있어 안내에 적는다
        this.#io.write(`\x1b]52;c;${Buffer.from(copied).toString('base64')}\x07`);
        const count = copied ? copied.split('\n').length : 0;
        this.#state = { ...this.#state, message: `${count}줄을 클립보드로 보냈습니다(터미널이 OSC 52를 받아야 붙여 넣을 수 있습니다)` };
        break;
      }
      case 'exit':
        pane.exitCopy();
        break;
    }
    this.#prevFrame = [];
  }

  #say(message: string): void {
    this.#state = { ...this.#state, message };
    this.#scheduleRender();
  }

  /** 지금 칸에 보이는 세션 */
  /**
   * 고른 칸에 그냥 셸을 연다(#873). 로그인 셸이고 스튜디오와 관문을 거치지 않는다.
   * 칸 해석기·복사 모드·마우스·붙여넣기는 세션 칸과 같다
   */
  async #openShell(slot: number, tab: string, auto = false): Promise<void> {
    if (this.#shells.size >= MAX_SHELLS) {
      this.#say(`셸 칸은 모든 탭을 합쳐 ${MAX_SHELLS}개까지입니다. 쓰지 않는 셸을 Ctrl-b x로 끝낸 뒤 다시 엽니다`);
      return;
    }
    // 같은 입력 조각의 다음 키가 탭을 바꿨을 수 있다. 셸은 부탁한 탭에 연다
    const chosen = this.#state.tab;
    const back = () => {
      if (chosen === tab) return;
      this.#state = showTab(this.#state, chosen);
      this.#slotsChanged();
    };
    if (chosen !== tab) {
      this.#state = showTab(this.#state, tab);
      if (this.#state.tab !== tab) return;
    }
    // 앞서 부탁한 셸이 이미 그 칸에 있으면 덮지 않는다(셸은 확인 없이 끝내지 않는다)
    if (isShellId(this.#state.slots[slot])) {
      back();
      this.#say(SHELL_TAKEN);
      return;
    }
    const id = `${SHELL_ID}${++this.#shellSeq}`;
    const dir = this.#shellCwd;
    const entry: ShellEntry = { ended: false, dir, own: !this.#keep };
    this.#shells.set(id, entry);
    if (auto) this.#state = { ...this.#state, freshShells: [...(this.#state.freshShells ?? []).filter((shell) => this.#shells.has(shell)), id] };
    const slots = [...this.#state.slots];
    slots[slot] = id;
    this.#state = { ...this.#state, slots, message: `셸을 열었습니다(검증 밖). ${this.#keep ? 'desk를 나가도 계속 돌고, 칸을 비우면 끝납니다' : 'desk를 나가거나 칸을 비우면 끝납니다'}` };
    // 해석기를 먼저 만들어 칸 크기를 안다. 앞서 칸에 있던 셸은 여기서 끝난다
    this.#slotsChanged();
    this.#saveLayout();
    const size = this.#ensurePanes().find((entry) => entry.id === id)?.size ?? { cols: 80, rows: 24 };
    back();
    if (this.#keep) {
      try {
        const kept = await this.#keep.open({ dir, env: shellEnvOf(this.#shellEnv), ...size });
        // 여는 동안 칸을 비웠다
        if (!this.#shells.has(id)) return kept.pty.kill();
        this.#sizes.set(id, `${size.cols}x${size.rows}`);
        this.#holdKept(id, entry, kept);
        this.#tellPlaces();
        this.#scheduleRender();
        return;
      } catch (error) {
        if (this.#restored || !this.#shells.has(id)) return;
        if (error instanceof ShellLimitError) {
          entry.ended = true;
          this.#notes.set(id, error.message);
          this.#scheduleRender();
          return;
        }
        entry.own = true;
        this.#say(`이 셸은 desk를 나가면 끝납니다. ${messageOf(error)}`);
      }
    }
    await this.#spawnOwn(id, entry, size);
  }

  /** desk가 직접 드는 셸 */
  async #spawnOwn(id: string, entry: ShellEntry, size: Size): Promise<void> {
    // 셸 통합(OSC 133)을 넣을 수 있는 셸(zsh·bash)이면 임시 파일로 넣는다. 사용자의 rc 파일은 고치지 않는다
    const plan = planShell(shellEnvOf(this.#shellEnv).SHELL || '/bin/sh', shellEnvOf(this.#shellEnv), this.#shellTmp ? { tmpRoot: this.#shellTmp } : {});
    entry.cleanup = plan.cleanup;
    try {
      const pty = await this.#spawnShell(plan.file, plan.args, { name: 'xterm-256color', cols: size.cols, rows: size.rows, cwd: entry.dir, env: plan.env });
      if (!this.#shells.has(id) || this.#restored) {
        // 띄우는 동안 칸을 비웠거나 desk를 나갔다
        pty.kill();
        plan.cleanup();
        return;
      }
      entry.pty = pty;
      if (plan.nonce)
        entry.exec = new ShellExec(
          plan.nonce,
          (data) => pty.write(data),
          (ask) => void this.#claudeTyped(id, entry, ask, (kind, text) => plan.answer?.(ask.q, kind, text)),
        );
      this.#sizes.set(id, `${size.cols}x${size.rows}`);
      pty.onData((data) => {
        entry.exec?.feed(data);
        this.#feed(id, data);
      });
      pty.onExit(({ exitCode }) => {
        entry.ended = true;
        entry.scriptOpen = false;
        entry.exec?.end();
        entry.cleanup?.();
        this.#notes.set(id, `셸이 끝났습니다(${exitCode}) · Ctrl-b x로 칸을 비웁니다`);
        this.#scheduleRender();
      });
    } catch (error) {
      entry.ended = true;
      plan.cleanup();
      this.#notes.set(id, `셸을 띄우지 못했습니다: ${messageOf(error)}`);
    }
    this.#scheduleRender();
  }

  /**
   * 셸 칸에서 인자 없이 claude를 쳤다(ADR-379). 그 폴더가 등록한 프로젝트면 칸을 검증 있는 세션으로 바꾸고, 아니면 평소의 claude를 켜게 한다.
   * 등록했는지 모르거나 세션을 열지 못하면 까닭만 말한다. 검사 없는 claude로 바꾸지 않는다
   */
  async #claudeTyped(id: string, entry: ShellEntry, ask: ClaudeAsk & { scripted: boolean }, answer: (kind: 'plain' | 'refuse', text: string) => void): Promise<void> {
    const prefix = this.#state.prefixLabel ?? 'Ctrl-b';
    let opening: string | undefined;
    const refuse = (why: string, left?: string) => {
      answer('refuse', `${why} 검사 없이 켜려면 command claude`);
      // 여는 중이라고 적어 둔 줄을 거둔다
      if (opening && this.#state.message === opening) this.#state = { ...this.#state, message: left };
      this.#scheduleRender();
    };
    try {
      entry.dir = ask.cwd;
      if (!this.#openHere) return answer('plain', '검사 없이 켭니다. 이 desk는 다른 컴퓨터의 스튜디오에 붙어 있습니다');
      const project = projectHere(ask.cwd, await this.#client.projects());
      if (!project) return answer('plain', `검사 없이 켭니다. ${worthOpening(ask.cwd, this.#shellEnv.HOME) ? `이 폴더에 검사를 붙이려면 ${prefix} n` : '프로젝트 폴더에서 치면 검사를 붙일 수 있습니다'}`);
      if (project.error) return refuse(`프로젝트 설정을 읽지 못해 세션을 열지 못했습니다: ${project.error}`);
      if (ask.scripted) return refuse('스크립트가 친 claude로는 세션을 열지 않습니다. jangseung new를 씁니다.');
      if (ask.jobs > 0) return refuse(`이 셸에서 도는 작업 ${ask.jobs}개가 끝나게 되어 세션으로 바꾸지 않았습니다. ${prefix} c로 연 셸에서 칩니다.`);
      if (this.#dockerReady && !(await this.#dockerReady())) return refuse('Docker가 꺼져 있어 세션을 열지 못했습니다. colima start나 Docker Desktop으로 켠 뒤 다시 칩니다.');
      if (!this.#client.createSession) return refuse('이 스튜디오에서는 세션을 만들 수 없습니다.');
      if (!entry.exec?.asking(ask.q)) return;
      opening = `${project.name} 세션을 여는 중입니다 · Ctrl-c로 그만둡니다`;
      this.#say(opening);
      const session = await this.#client.createSession(project.id, 'claude-code');
      void this.#poll();
      const [cols, rows] = (this.#sizes.get(id) ?? '80x24').split('x').map(Number);
      try {
        // 칸을 바꾸기 전에 연다. 열지 못하면 셸이 그대로 남아 까닭을 보인다
        await this.#client.open(session.id, cols!, rows!);
      } catch (error) {
        return refuse(`세션의 터미널을 열지 못했습니다: ${messageOf(error)}`, '만든 세션은 사이드바에 있습니다');
      }
      // 기다리다 Ctrl-C를 눌렀거나 칸을 비웠으면 그 자리를 빼앗지 않는다
      if (this.#restored || this.#shells.get(id) !== entry || !entry.exec.asking(ask.q)) {
        this.#say('칸은 그대로 두었습니다. 만든 세션은 사이드바에 있습니다');
        return;
      }
      this.#state = { ...replacePane(this.#state, id, session.id, project.name), message: `검사 있는 세션 · 원본이 아닌 복사본에서 일함 · 결과는 ${prefix} i 올리기(PR)` };
      this.#slotsChanged();
      this.#saveLayout();
      this.#scheduleRender();
    } catch (error) {
      refuse(`세션을 열지 못했습니다: ${messageOf(error)}`);
    }
  }

  /** 떼어 든 셸을 칸에 잇는다 */
  #holdKept(id: string, entry: ShellEntry, { key, pty, nonce }: KeptShell): void {
    const listen = () => (entry.exec = nonce ? new ShellExec(nonce, (data) => pty.write(data, true)) : undefined);
    entry.pty = pty;
    entry.key = key;
    listen();
    pty.onData((data) => {
      entry.exec?.feed(data);
      this.#feed(id, data);
    });
    pty.onScreen((screen) => {
      // 사이에 빠진 출력이 있다. 명령의 출력과 종료 코드를 이어 읽을 수 없다
      entry.exec?.end('desk가 셸의 출력을 따라가지 못해 놓쳤습니다. 명령은 셸에서 계속 돕니다');
      listen();
      this.#redrawShell(id, entry, pty, screen);
    });
    pty.onClaude((ask) => {
      entry.exec?.asked(ask.q);
      void this.#claudeTyped(id, entry, ask, (kind, text) => pty.answer(ask.q, kind, text));
    });
    pty.onSize(({ cols, rows, other }) => {
      entry.other = other ? { cols, rows } : undefined;
      if (other) this.#notes.set(id, `다른 desk의 크기(${cols}x${rows})로 보입니다 · 여기에 입력하면 이 칸에 맞춥니다`);
      else if (!entry.ended) this.#notes.delete(id);
      this.#ensurePanes();
      this.#scheduleRender();
    });
    pty.onExit(({ exitCode }) => {
      entry.ended = true;
      entry.scriptOpen = false;
      entry.exec?.end();
      this.#notes.set(id, `${exitCode === LOST ? '셸을 들던 프로세스가 죽어 셸도 끝났습니다' : `셸이 끝났습니다(${exitCode})`} · Ctrl-b x로 칸을 비웁니다`);
      this.#scheduleRender();
    });
  }

  /** 화면 한 벌을 받았다. 해석기를 새로 만들어 그 크기로 그린 뒤 칸 크기로 돌아온다 */
  #redrawShell(id: string, entry: ShellEntry, pty: KeptShell['pty'], screen: ShellScreen): void {
    if (this.#restored) return;
    if (this.#state.copy && this.#focused() === id) this.#state = { ...this.#state, copy: undefined };
    const size = this.#sizes.get(id);
    this.#dropPane(id);
    if (!this.#visible().includes(id)) {
      // 가려진 탭의 칸이다. 해석기는 보일 때 만들고 그때 다시 붙는다
      entry.attach = (next) => pty.attach(next);
      return;
    }
    if (size) this.#sizes.set(id, size);
    this.#ensurePanes();
    const pane = this.#panes.get(id)!;
    pane.resize(screen.cols, screen.rows);
    void pane.write(screen.data).then(() => {
      this.#prevFrame = [];
      this.#ensurePanes();
      this.#scheduleRender();
    });
  }

  /** 켤 때 돌고 있던 셸을 칸에 놓는다. 붙는 것은 칸이 보일 때다 */
  #adoptShells(): void {
    const keep = this.#keep;
    if (!keep) return;
    const { state, placed } = placeShells(this.#state, keep.shells);
    this.#state = state;
    for (const { key, id } of placed) {
      const shell = keep.shells.find((entry) => entry.key === key)!;
      const entry: ShellEntry = { ended: false, dir: shell.dir, own: false, attach: (size) => shell.pty.attach(size) };
      this.#shells.set(id, entry);
      this.#holdKept(id, entry, shell);
      this.#shellSeq = Math.max(this.#shellSeq, Number(id.slice(SHELL_ID.length)));
    }
    const left = keep.shells.length - placed.length;
    // 지난 칸이 그대로 보여, 다른 폴더에서 켠 사람이 그 폴더의 셸로 알고 명령을 칠 수 있다
    const shown = this.#shells.get(this.#state.slots[this.#state.focus] ?? '')?.dir;
    const elsewhere = this.#openHere && shown !== undefined && !sameFolder(shown, this.#shellCwd);
    const folder = fit((basename(this.#shellCwd) || this.#shellCwd).replace(/[\u0000-\u001f\u007f-\u009f]/g, ''), 20).trimEnd();
    const news = [placed.length ? `돌고 있던 셸 ${placed.length}개에 다시 붙었습니다${elsewhere ? ` · 지금 폴더(${folder})는 Ctrl-b c` : ''}` : '', left ? `놓을 칸이 없는 셸 ${left}개는 계속 돕니다. 칸을 비우고 desk를 다시 켜면 보입니다` : '', keep.notice ?? ''];
    const message = [this.#state.message, ...news].filter(Boolean).join(' / ');
    if (message) this.#state = { ...this.#state, message };
    // 저장된 세션이 없어 카드 화면으로 시작했어도 셸이 보이는 칸에 있으면 칸 화면부터 보인다
    if (this.#state.view === 'space' && this.#visible().some(isShellId)) this.#state = { ...this.#state, view: undefined };
  }

  /** 떼어 든 쪽에 셸마다의 자리를 알린다. 다음 desk가 그 자리에 놓는다 */
  #tellPlaces(): void {
    if (!this.#keep || this.#restored) return;
    this.#keep.place(
      allPanes(this.#state).flatMap(({ tab, panes }) =>
        panes.slots.flatMap((id, slot) => {
          const key = id === undefined ? undefined : this.#shells.get(id)?.key;
          return key === undefined ? [] : [{ key, pane: id!, tab: tab.id, slot }];
        }),
      ),
    );
  }

  /** 셸 칸 비우기: 끝난 셸은 바로 비우고, 살아 있는 셸은 한 번 묻는다(셸에서 돌던 빌드·서버도 끝난다) */
  #closeShell(id: string, confirmed: boolean): void {
    const shell = this.#shells.get(id);
    if (shell && !shell.ended && !confirmed) {
      this.#state = { ...this.#state, confirm: { action: 'close', id, title: '셸' } };
      return;
    }
    // 순번이 아니라 id로 찾는다: 같은 입력 조각의 뒤 키가 칸을 나누면 순번이 밀린다
    const slot = this.#state.slots.indexOf(id);
    if (slot < 0) return;
    const slots = [...this.#state.slots];
    slots[slot] = undefined;
    this.#state = { ...this.#state, slots, message: '셸을 끝내고 칸을 비웠습니다' };
    this.#slotsChanged();
    this.#saveLayout();
  }

  #visible(): string[] {
    // 활동 기록 칸(#1411)은 터미널이 없으니 해석기도 통로도 만들지 않는다
    return this.#state.slots.slice(0, this.#state.layout).filter((id): id is string => Boolean(id) && !isPinId(id));
  }

  /** 가려진 탭의 세션 가운데 해석기와 통로를 두는 것: 최근에 본 탭부터 MAX_HIDDEN_SESSIONS개까지(해석기가 이미 있는 것만) */
  #keptHidden(): Set<string> {
    const hidden = allPanes(this.#state)
      .filter(({ tab }) => tab.id !== this.#state.tab)
      .sort((a, b) => (this.#tabSeen.get(b.tab.id) ?? 0) - (this.#tabSeen.get(a.tab.id) ?? 0));
    const kept = new Set<string>();
    for (const { panes } of hidden) {
      const sessions = panes.slots.filter((id): id is string => id !== undefined && !isShellId(id) && !isPinId(id) && this.#panes.has(id));
      // 탭 하나를 통째로 둔다. 넘치면 그 탭과 더 오래된 탭을 버린다
      if (kept.size + sessions.length > MAX_HIDDEN_SESSIONS) break;
      for (const id of sessions) kept.add(id);
    }
    return kept;
  }

  /** 고른 탭이 바뀌었으면 고르던 글과 복사 모드를 풀고 본 차례를 적는다 */
  #tabShown(): void {
    if (this.#shownTab === this.#state.tab) return;
    this.#tabSeen.set(this.#shownTab, ++this.#tabClock);
    this.#shownTab = this.#state.tab;
    this.#tabSeen.set(this.#shownTab, ++this.#tabClock);
    this.#clearSelection();
    for (const pane of this.#panes.values()) if (pane.inCopy) pane.exitCopy();
  }

  /** 칸 구성이 바뀌었다: 새 칸의 통로를 먼저 열고(늦게 붙은 칸이 출력을 놓치지 않게) 칸 크기에 맞춰 터미널을 연다 */
  #slotsChanged(): void {
    this.#tabShown();
    const visible = new Set(this.#visible());
    // 칸에서 빠진 세션의 해석기는 버린다(다시 열면 스튜디오가 최근 출력을 다시 보낸다). 세션과 CLI는 계속 돈다
    // 셸 칸은 어느 탭의 칸 자리에도 없을 때만 끝낸다(x로 비우거나 탭을 닫았을 때). 가려진 셸은 계속 돌고 해석기도 출력을 받는다
    const held = new Set(allSlots(this.#state).filter((id) => isShellId(id)));
    for (const [id, shell] of this.#shells) {
      if (held.has(id)) continue;
      if (!shell.ended) shell.pty?.kill();
      shell.exec?.end();
      shell.cleanup?.();
      this.#shells.delete(id);
      this.#paused.delete(id);
    }
    const kept = this.#keptHidden();
    for (const id of this.#panes.keys()) {
      if (visible.has(id) || held.has(id) || kept.has(id)) continue;
      this.#dropPane(id);
      this.#closed.delete(id);
    }
    this.#prevFrame = [];
    // 칸에 고정한 활동 기록(#1411)이 늘거나 줄었으면 받기도 맞춘다
    this.#syncActivity();
    // 해석기를 먼저 만들어 둔다: 통로가 열리자마자 오는 최근 출력을 받을 자리가 있어야 한다
    this.#ensurePanes();
    this.#syncStreams();
    this.#syncPanes();
  }

  #dropPane(id: string): void {
    this.#panes.get(id)?.dispose();
    this.#panes.delete(id);
    this.#sizes.delete(id);
    this.#notes.delete(id);
  }

  /**
   * 터미널 출력을 해석기에 넣는다. 밀린 양이 많으면 셸은 잠시 멈추고, 세션은 해석기를 버리고 통로를 다시 열어 최근 출력부터 받는다(ADR-375).
   * 해석기가 받기를 거절해도 desk는 죽지 않는다
   */
  #feed(id: string, data: string | Buffer): void {
    const pane = this.#panes.get(id);
    if (!pane) return;
    const shell = isShellId(id) ? this.#shells.get(id) : undefined;
    const drained = () => {
      if (shell?.pty && this.#paused.has(id) && pane.pending < SHELL_RESUME) {
        this.#paused.delete(id);
        if (!shell.ended) shell.pty.resume();
      }
    };
    pane.write(data).then(
      () => {
        drained();
        // 가려진 칸의 출력은 화면을 다시 그리지 않는다
        if (this.#panes.get(id) === pane && this.#visible().includes(id)) this.#scheduleRender();
      },
      () => {
        if (shell) drained();
        else this.#replay(id, pane);
      },
    );
    if (shell?.pty && !this.#paused.has(id) && pane.pending > SHELL_PAUSE) {
      this.#paused.add(id);
      shell.pty.pause();
    } else if (!shell && pane.pending > SESSION_REPLAY) this.#replay(id, pane);
  }

  /** 밀린 세션 칸을 처음부터 다시 받는다 */
  #replay(id: string, pane: PaneTerminal): void {
    if (this.#restored || this.#panes.get(id) !== pane) return;
    const stream = this.#streams.get(id);
    stream?.controller.abort();
    clearTimeout(stream?.timer);
    this.#streams.delete(id);
    if (this.#state.copy && this.#focused() === id) this.#state = { ...this.#state, copy: undefined };
    const size = this.#sizes.get(id);
    this.#dropPane(id);
    if (!this.#visible().includes(id)) return;
    if (size) this.#sizes.set(id, size);
    this.#ensurePanes();
    this.#syncStreams();
    this.#prevFrame = [];
    this.#scheduleRender();
  }

  /**
   * 칸에 있는 세션마다 해석기를 만들고, 화면에 놓인 칸은 그 크기에 맞춘다(스튜디오에는 알리지 않는다).
   * 크게 보기로 가려진 칸은 크기를 그대로 둔다. 그 세션은 통로로 계속 받고, 크게 보기를 풀면 원래 자리로 돌아온다
   */
  #ensurePanes(): Array<{ id: string; size: { cols: number; rows: number } }> {
    const { cols, rows } = this.#size();
    const shown = placePanes(cols, rows, this.#state).panes;
    // 하나만 보이는 동안(크게 보기·좁음) 새로 여는 가려진 칸은 제자리 크기, 그것도 없으면 보이는 칸 크기로 시작한다
    const base = placePanes(cols, rows, { ...this.#state, zoom: false }).panes;
    const placed: Array<{ id: string; size: { cols: number; rows: number } }> = [];
    this.#state.slots.forEach((id, slot) => {
      if (!id || slot >= this.#state.layout || isPinId(id)) return;
      const rect = shown.find((entry) => entry.slot === slot)?.rect;
      let pane = this.#panes.get(id);
      if (!pane) {
        const first = terminalSize(rect ?? base.find((entry) => entry.slot === slot)?.rect ?? shown[0]!.rect);
        pane = new PaneTerminal(first.cols, first.rows, { truecolor: this.#truecolor });
        const sessionId = id;
        pane.onResponse((data) => {
          if (Date.now() < (this.#quietUntil.get(sessionId) ?? 0)) return;
          // 떼어 든 셸에는 든 쪽이 답한다
          if (isShellId(sessionId)) {
            if (this.#shells.get(sessionId)?.own) this.#send(sessionId, data);
          }
          else this.#client.input(sessionId, data).catch(() => {});
        });
        // 칸 안 CLI의 벨은 칸 머리에 보이고 밖 터미널 벨로 잇는다. 다시 받는 옛 출력의 벨은 울리지 않는다
        pane.onBell(() => {
          if (Date.now() < (this.#quietUntil.get(sessionId) ?? 0)) return;
          // 보고 있는 칸의 벨은 밖으로 잇지 않는다(#922)
          if (this.#seeing(sessionId)) return;
          if (sessionId !== this.#focused()) this.#bells.add(sessionId);
          if (this.#notify) this.#io.write('\x07');
          this.#scheduleRender();
        });
        this.#panes.set(id, pane);
      }
      if (!rect) return;
      const size = terminalSize(rect);
      const drawn = this.#shells.get(id)?.other ?? size;
      pane.resize(drawn.cols, drawn.rows);
      placed.push({ id, size });
    });
    return placed;
  }

  /** 해석기를 맞추고, 크기가 바뀐 칸만 스튜디오에 알린다(처음은 열기, 그다음은 크기) */
  #syncPanes(): void {
    clearTimeout(this.#resizeTimer);
    for (const { id, size } of this.#ensurePanes()) {
      // 선을 끄는 동안에는 크기를 알리지 않는다(놓을 때 한 번). 새 칸의 열기는 한다
      if (this.#lineDrag && this.#sizes.has(id)) continue;
      if (isShellId(id)) {
        const key = `${size.cols}x${size.rows}`;
        const shell = this.#shells.get(id);
        if (!shell?.pty || shell.ended || this.#sizes.get(id) === key) continue;
        this.#sizes.set(id, key);
        if (shell.attach) {
          shell.attach(size);
          shell.attach = undefined;
        } else shell.pty.resize(size.cols, size.rows);
        continue;
      }
      // 끝난 터미널은 창 크기를 바꿨다고 다시 띄우지 않는다(CLI가 새로 뜬다). 사람이 다시 고르면 연다
      if (this.#closed.has(id)) continue;
      const key = `${size.cols}x${size.rows}`;
      const previous = this.#sizes.get(id);
      if (previous === key) continue;
      this.#sizes.set(id, key);
      // 처음은 열기(이미 열린 터미널이면 스튜디오가 크기만 맞춘다), 그다음부터는 크기만 알린다
      const opening = previous === undefined;
      const request = opening ? this.#client.open(id, size.cols, size.rows) : this.#client.resize(id, size.cols, size.rows);
      if (opening) {
        const settled = request.then(
          () => true,
          () => false,
        );
        this.#opening.set(id, settled);
        void settled.then(() => {
          if (this.#opening.get(id) === settled) this.#opening.delete(id);
        });
      }
      request.catch((error: unknown) => {
        // 멈춘 세션이면 스튜디오가 409로 답한다. 이어서 작업하면 켜진 뒤 칸을 다시 연다
        const stopped = error instanceof StudioRequestError && error.status === 409 && this.#state.items.find((entry) => entry.id === id)?.state === 'stopped';
        this.#notes.set(id, stopped ? '멈춘 세션입니다 · Ctrl-b r로 이어서 작업합니다' : `${messageOf(error)} · Ctrl-b Enter로 다시 엽니다`);
        if (opening) this.#markClosed(id);
        this.#scheduleRender();
      });
    }
  }

  /** 터미널이 없다: 다음에 열 때는 열기를 보낸다(크기만 보내면 스튜디오가 조용히 무시한다) */
  #markClosed(id: string): void {
    this.#closed.add(id);
    this.#sizes.delete(id);
  }

  /** 해석기가 있는 세션마다 통로 하나(보이는 칸과 두고 있는 가려진 탭). 빠진 세션의 통로만 닫고, 새로 들어온 세션의 통로만 연다 */
  #syncStreams(): void {
    for (const [id, entry] of this.#streams) {
      if (this.#panes.has(id)) continue;
      entry.controller.abort();
      clearTimeout(entry.timer);
      this.#streams.delete(id);
      this.#quietUntil.delete(id);
    }
    for (const id of this.#panes.keys()) if (!isShellId(id) && !this.#streams.has(id)) this.#openStream(id);
  }

  /**
   * 닫힌 터미널을 다시 열 때 통로도 새로 연다. 세션을 멈추면 스튜디오가 그 터미널을 버리고 이어서 열 때 새로 만드는데,
   * 쥐고 있던 통로는 끊기지 않은 채 버린 터미널에 남아 새 CLI의 출력이 오지 않는다(멈춘 세션에 연 통로는 처음부터 붙지 못했다)
   */
  #renewStream(id: string): void {
    const entry = this.#streams.get(id);
    if (!entry) return;
    entry.controller.abort();
    clearTimeout(entry.timer);
    this.#openStream(id);
  }

  #openStream(id: string): void {
    // 통로를 새로 열면 스튜디오가 이 세션의 최근 출력부터 다시 보낸다. 앞 내용을 지우고 그것으로 다시 그린다
    this.#panes.get(id)?.restart();
    this.#quietUntil.set(id, Date.now() + REPLAY_QUIET_MS);
    const controller = new AbortController();
    const entry: { controller: AbortController; timer?: NodeJS.Timeout } = { controller };
    this.#streams.set(id, entry);
    this.#client
      .stream([id], (sessionId, message) => this.#onTerminal(sessionId, message), controller.signal)
      .then(() => {
        if (!controller.signal.aborted) throw new Error('스튜디오가 터미널 통로를 닫았습니다');
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted || this.#restored || this.#streams.get(id) !== entry) return;
        this.#say(`터미널 통로가 끊겼습니다: ${messageOf(error)} — 다시 붙는 중`);
        entry.timer = setTimeout(() => {
          if (this.#streams.get(id) !== entry) return;
          this.#streams.delete(id);
          if (!this.#panes.has(id)) return;
          this.#openStream(id);
          // 스튜디오를 다시 띄웠으면 터미널이 없다. 이 칸을 다시 연다(열려 있으면 스튜디오가 크기만 맞춘다)
          if (!this.#closed.has(id)) this.#sizes.delete(id);
          this.#syncPanes();
        }, RECONNECT_MS);
      });
  }

  #onTerminal(id: string, message: DeskTerminalMessage): void {
    const pane = this.#panes.get(id);
    switch (message.kind) {
      case 'data':
        if (pane) this.#feed(id, Buffer.from(message.data, 'base64'));
        return;
      case 'status':
        if (message.state === 'open') {
          this.#notes.delete(id);
          this.#closed.delete(id);
        } else if (message.state === 'opening') this.#notes.set(id, '여는 중');
        else {
          this.#notes.set(id, `${message.message ?? '터미널이 닫혔습니다'} · Ctrl-b Enter로 다시 엽니다`);
          this.#markClosed(id);
        }
        break;
      case 'exit':
        this.#notes.set(id, `터미널이 끝났습니다${message.code === null ? '' : `(${message.code})`} · Ctrl-b Enter로 다시 엽니다`);
        this.#markClosed(id);
        break;
      case 'warning':
        this.#state = { ...this.#state, message: `⚠ ${message.message}` };
        break;
      case 'cli':
        break;
    }
    this.#scheduleRender();
  }

  /**
   * 사용량을 받는다(#889). force가 아니면 받은 지 1분이 안 됐을 때 묻지 않는다(사용량 화면을 여닫을 때마다 묻지 않게).
   * 받으면 세션 카드의 막대(state.limits)도 새로 잇는다. 읽지 못하면 받았던 값은 두고 까닭만 남긴다
   */
  async #fetchUsage(options: { refresh: boolean; force: boolean }): Promise<void> {
    const limits = this.#client.limits;
    if (!limits) {
      if (!this.#state.usage) this.#state = { ...this.#state, usage: { accounts: [], unsupported: true } };
      this.#scheduleRender();
      return;
    }
    const received = this.#state.usage?.receivedAt;
    if (!options.force && received !== undefined && Date.now() - received < USAGE_POLL_MS) return;
    if (this.#usageFetching) return;
    this.#usageFetching = true;
    const asked = options.refresh ? this.#state.message : undefined;
    try {
      // 쓴 양(#925)은 함께 묻되, 읽지 못해도(옛 스튜디오) 한도는 그대로 보인다
      const spendCall = this.#client.spend;
      const [read, spend] = await Promise.all([limits.call(this.#client, options.refresh), spendCall ? spendCall.call(this.#client).catch(() => undefined) : undefined]);
      if (this.#restored) return;
      // 가장 빠듯한 계정이 맨 위다(#925). 고른 카드는 차례가 바뀌어도 같은 계정에 둔다
      const accounts = usageAccounts(read.accounts);
      const warning = read.warning;
      const count = accounts.length;
      const previous = this.#state.usage;
      const selectedId = this.#state.usageSelected !== undefined ? previous?.accounts[this.#state.usageSelected]?.id : undefined;
      const reselected = selectedId !== undefined ? accounts.findIndex((entry) => entry.id === selectedId) : -1;
      const keptSpend = spend ?? previous?.spend;
      this.#state = {
        ...this.#state,
        usage: { accounts, receivedAt: Date.now(), ...(warning ? { warning } : {}), ...(keptSpend ? { spend: keptSpend } : {}) },
        limits: sessionLimits(this.#state.items, read.accounts),
        ...this.#concurrentMessage(this.#state.items, read.accounts),
        ...(this.#state.usageSelected !== undefined ? { usageSelected: reselected >= 0 ? reselected : Math.max(0, Math.min(count - 1, this.#state.usageSelected)) } : {}),
        ...(asked !== undefined && this.#state.message === asked ? { message: '사용량을 다시 읽었습니다(계정마다 최소 간격은 스튜디오가 지킵니다)' } : {}),
      };
    } catch (error) {
      if (this.#restored) return;
      const previous = this.#state.usage;
      this.#state = {
        ...this.#state,
        usage: { accounts: previous?.accounts ?? [], ...(previous?.receivedAt !== undefined ? { receivedAt: previous.receivedAt } : {}), ...(previous?.spend ? { spend: previous.spend } : {}), error: messageOf(error) },
        ...(asked !== undefined && this.#state.message === asked ? { message: undefined } : {}),
      };
    } finally {
      this.#usageFetching = false;
    }
    this.#scheduleRender();
  }

  async #poll(): Promise<void> {
    // 앞 요청이 끝나기 전에는 새로 묻지 않는다(느린 스튜디오에 요청이 쌓이고 늦게 온 옛 목록이 새 목록을 덮지 않게)
    // 목록 통로(#923)가 살아 있으면 묻지 않는다
    if (this.#polling || this.#agentsLive) return;
    this.#polling = true;
    try {
      const received = (await this.#client.agents()).items;
      // 묻는 사이 통로가 붙어 더 새 목록을 받았으면 늦게 온 이 목록으로 덮지 않는다
      if (!this.#agentsLive) this.#applyItems(received);
    } catch (error) {
      this.#say(`세션 목록을 받지 못했습니다: ${messageOf(error)}`);
    } finally {
      this.#polling = false;
    }
  }

  /** 받은 목록을 쓴다(묻기와 목록 통로가 같이 쓴다). 세션이 없는 항목은 뺀다. 지난번과 같으면 아무것도 하지 않는다 */
  #applyItems(all: DeskItem[]): void {
    const received = openableItems(all);
    // 고르기가 끝나면 같은 목록이라도 급한 순으로 다시 놓아야 하므로 순서를 지키는 중인지도 비교에 넣는다
    const hold = this.#holdOrder();
    const key = `${hold ? 1 : 0}${JSON.stringify(received)}`;
    if (key === this.#itemsKey) return;
    this.#itemsKey = key;
    this.#announce(received);
    // 급한 순으로 놓는다(#922). 사이드바·빠른 전환·카드를 고르는 동안은 앞 순서를 지킨다. 고르던 세션은 그대로 고른다
    const items = hold ? keepOrder(this.#state.items, received) : byUrgency(received, new Set(this.#state.unseenDone ?? []));
    const usage = this.#state.usage;
    let selected = reselect(this.#state.items, this.#state.selected, items);
    // 새 요청으로 만든 세션이 목록에 나오면 그것을 고른다(#956). 카드 화면과 맨 위 머리가 그 스페이스를 따라간다
    if (this.#follow) {
      const at = deskSessions(items).findIndex((entry) => entry.id === this.#follow);
      if (at >= 0) {
        selected = at;
        this.#follow = undefined;
      }
    }
    this.#state = { ...this.#state, items, selected, ...(usage?.accounts.length ? { limits: sessionLimits(items, usage.accounts), ...this.#concurrentMessage(items, usage.accounts) } : {}) };
    // 스페이스가 목록에서 사라졌어도 그 탭의 셸에는 갈 수 있어야 한다
    const adopted = adoptOrphanTabs(this.#state);
    if (adopted !== this.#state) {
      this.#state = adopted;
      this.#slotsChanged();
      this.#saveLayout();
    }
    this.#syncPermissions();
    this.#reopenResumed(items);
    this.#clearSeen();
    this.#scheduleRender();
  }

  /** 권한을 묻는 세션의 내용을 받는다(ADR-386). 권한이 풀렸거나 다른 권한으로 바뀐 것은 바로 지운다. 한 권한에 한 번만 묻는다 */
  #syncPermissions(): void {
    const asking = this.#state.items.filter(asksPermission);
    const entries = asking.flatMap((item) => {
      const peek = peekFor(item, this.#state.permissions?.[item.id]);
      return peek ? [[item.id, peek] as const] : [];
    });
    this.#state = { ...this.#state, permissions: Object.fromEntries(entries) };
    const before = this.#permissionAsked;
    this.#permissionAsked = new Map(asking.map((item) => [item.id, item.permissionAt]));
    for (const item of asking) if (before.get(item.id) !== item.permissionAt) void this.#loadPermission(item.id);
  }

  async #loadPermission(id: string): Promise<void> {
    const load = this.#client.agentActivity;
    if (!load) return;
    let raw: unknown;
    try {
      raw = (await load.call(this.#client, id)).permission;
    } catch {
      // 옛 스튜디오거나 볼 권한이 없다. 무엇을 묻는지 한 줄(terminal.message)은 목록에 있다
      return;
    }
    // 받는 사이 권한이 풀렸거나 바뀌었으면 버린다
    const item = this.#state.items.find((entry) => entry.id === id);
    const peek = item && peekFor(item, raw);
    if (this.#restored || !peek) return;
    this.#state = { ...this.#state, permissions: { ...this.#state.permissions, [id]: peek } };
    this.#scheduleRender();
  }

  /**
   * 목록 통로(#923)를 연다. 목록이 오는 동안은 묻기를 쉬고, 끊기면 묻기로 돌아가 RECONNECT_MS 뒤 다시 연다.
   * 옛 스튜디오(404)면 다시 열지 않는다. 손님에 통로가 없으면 아무것도 하지 않는다
   */
  #openAgentsStream(): void {
    const open = this.#client.agentsStream;
    if (!open || this.#restored) return;
    const controller = new AbortController();
    this.#agentsAbort = controller;
    const reconnect = (): void => {
      this.#agentsLive = false;
      if (this.#restored || controller.signal.aborted) return;
      this.#agentsRetry = setTimeout(() => this.#openAgentsStream(), RECONNECT_MS);
    };
    open
      .call(
        this.#client,
        (overview) => {
          if (controller.signal.aborted) return;
          this.#agentsLive = true;
          this.#applyItems(overview.items);
        },
        controller.signal,
      )
      .then(reconnect, (error: unknown) => {
        this.#agentsLive = false;
        if (error instanceof StudioRequestError && error.status === 404) return;
        reconnect();
      });
  }

  /** 사람이 목록을 고르는 중이다: 사이드바 고르기, 빠른 전환, 카드 화면에서 방금 키를 누름 */
  #holdOrder(): boolean {
    const state = this.#state;
    return state.browsing === true || state.switcher !== undefined || state.tree !== undefined || (state.view === 'space' && Date.now() - this.#lastKeyAt < HOLD_ORDER_MS);
  }

  /** 이어서 작업한 세션이 켜졌으면 칸을 다시 연다. 켜지 못했으면 그만 기다린다 */
  #reopenResumed(items: readonly DeskItem[]): void {
    for (const id of [...this.#resuming]) {
      const item = items.find((entry) => entry.id === id);
      if (item && NOT_READY.includes(item.state)) continue;
      this.#resuming.delete(id);
      if (!item || !this.#panes.has(id)) continue;
      if (item.state === 'error') {
        // 까닭은 스튜디오가 준 한 줄이다(#943). 웹 화면은 없다 — 여기서 보이고 다시 켜는 키를 적는다
        // 칸 머리는 좁아 뒤가 잘린다. 할 일(키)을 까닭보다 앞에 둔다
        this.#notes.set(id, `켜지 못했습니다 · Ctrl-b r 다시 켜기${item.reason ? ` · ${oneLineReason(item.reason)}` : ''}`);
        continue;
      }
      this.#notes.delete(id);
      this.#closed.delete(id);
      this.#sizes.delete(id);
      this.#renewStream(id);
      this.#syncPanes();
    }
  }

  /** 새 요청을 연다. projectId를 주면 그 프로젝트를 골라 요청 쓰기로 바로 간다(폴더를 등록한 뒤, #916) */
  async #openPrompt(projectId?: string, note?: string, here = this.#openHere && this.#outsideSession()): Promise<void> {
    // 셸에서 cd한 뒤 claude를 쳤으면 그 폴더다
    const folder = this.#shells.get(this.#state.slots[this.#state.focus] ?? '')?.dir ?? this.#shellCwd;
    try {
      const [projects, rules, accounts] = await Promise.all([
        this.#client.projects(),
        this.#client.rules().catch(() => ({ allowed: [] as string[] })),
        // 계정 목록(#885)을 받지 못하면(옛 스튜디오, 개인 PC 모드 아님) 지금처럼 CLI만 고른다
        this.#client.accounts().catch((): DeskAccount[] => []),
      ]);
      // 등록한 내 프로젝트를 앞에, 저장소 예제를 뒤에 두고 고른 세션의 프로젝트로 시작한다(#945)
      const listed = promptProjects(
        // 설정이 틀린 프로젝트는 빼고, 폴더가 없어진 것은 빼거나 다시 이을 수 있게 남긴다
        projects
          .filter((project) => !project.error || project.missing)
          .map((project) => ({ id: project.id, name: project.name, ...(project.folder ? { folder: project.folder } : {}), ...(project.missing ? { missing: true } : {}) })),
        this.#state.items,
        this.#state.selected,
      );
      const choices = listed.projects;
      const local = here && projectId === undefined ? projectHere(folder, choices) : undefined;
      if (here && projectId === undefined && !local && worthOpening(folder, this.#shellEnv.HOME)) {
        const effects: Effect[] = [];
        this.#state = { ...openFolderScreen(this.#state, effects, 'prompt', undefined, folder), message: note };
        for (const effect of effects) this.#apply(effect);
        this.#scheduleRender();
        return;
      }
      if (choices.length === 0) {
        // 처음 쓰는 사람: 내 폴더를 프로젝트로 등록하는 화면을 바로 연다(#916)
        const effects: Effect[] = [];
        this.#state = { ...openFolderScreen(this.#state, effects, 'prompt'), message: `${note ? `${note} · ` : ''}열 수 있는 프로젝트가 없습니다. 내 폴더를 프로젝트로 등록합니다` };
        for (const effect of effects) this.#apply(effect);
        this.#scheduleRender();
        return;
      }
      const given = projectId ? choices.findIndex((project) => project.id === projectId && !project.missing) : -1;
      this.#state = {
        ...this.#state,
        message: note,
        prompt: {
          step: (choices.length === 1 && !choices[0]!.missing) || given >= 0 ? 'request' : 'project',
          projects: choices,
          projectIndex: given >= 0 ? given : local ? choices.indexOf(local) : listed.index,
          text: '',
          // 터미널로 띄울 수 없는 AI는 고를 수 없다(스튜디오가 거절한다)
          ...promptChoices(rules.allowed.filter((backend) => TERMINAL_BACKENDS.includes(backend)), accounts),
          choice: 0,
        },
      };
      this.#scheduleRender();
      void this.#checkDocker();
    } catch (error) {
      this.#say(`새 요청을 열지 못했습니다: ${messageOf(error)}`);
    }
  }

  /** 지금 폴더를 먼저 볼 자리인가: 고른 칸이 세션이 아니고, 카드 화면에서 다른 세션을 고르고 있지도 않다 */
  #outsideSession(): boolean {
    if (this.#state.view === 'space' && deskSessions(this.#state.items).length > 0) return false;
    const id = this.#state.slots[this.#state.focus];
    return id === undefined || isShellId(id);
  }

  async #checkDocker(): Promise<void> {
    if (!this.#dockerReady || (await this.#dockerReady()) || !this.#state.prompt) return;
    this.#state = { ...this.#state, prompt: { ...this.#state.prompt, dockerOff: true } };
    this.#scheduleRender();
  }

  #schedulePreview(text: string): void {
    clearTimeout(this.#previewTimer);
    if (!text.trim()) {
      if (this.#state.prompt) this.#state = { ...this.#state, prompt: { ...this.#state.prompt, preview: undefined } };
      return;
    }
    this.#previewTimer = setTimeout(() => {
      this.#client
        .preview(text)
        .then((preview) => {
          const prompt = this.#state.prompt;
          if (!prompt || prompt.text !== text) return;
          this.#state = { ...this.#state, prompt: { ...prompt, preview: previewLine(preview) } };
          this.#scheduleRender();
        })
        .catch(() => {});
    }, PREVIEW_DELAY_MS);
  }

  async #submit(projectId: string, request: string, choice: string, allowCheckChanges = false): Promise<void> {
    // 답이 오기 전에 탭을 바꾸면 화면을 옮기지 않는다
    const sentTab = this.#state.tab;
    const projectName = this.#state.prompt?.projects.find((project) => project.id === projectId)?.name;
    try {
      const result = await this.#client.start({ projectId, request, choice, ...(allowCheckChanges ? { allowCheckChanges: true } : {}) });
      this.#follow = result.session.id;
      const space = projectName ?? currentTab(this.#state).space;
      // 고른 칸에 셸이 돌고 있으면 덮지 않는다(셸은 x와 나가기로만 끝낸다). 세션은 사이드바에서 연다
      let shellTaken = false;
      if (this.#state.tab !== sentTab) this.#state = placeQuietly(this.#state, result.session.id, space, sentTab);
      else {
        const opened = openSession(this.#state, result.session.id, { how: 'focus', space: space || undefined });
        shellTaken = opened.result === 'shell-taken' || opened.result === 'full';
        this.#state = opened.state;
      }
      const target = this.#state.prompt?.labels?.[choice] ?? backendLabel(result.routing?.backend ?? (choice === 'rules' ? undefined : splitChoice(choice).backend));
      const message = result.sendError
        ? `${target} 세션을 만들었지만 요청을 보내지 못했습니다: ${result.sendError}`
        : result.terminal?.pasteError && result.terminal.pasted
        ? // 요청은 CLI에 넘겼고 CLI가 시작 창(폴더 신뢰 등)에서 사람을 기다린다(#966). 카드와 확인 필요 줄에도 "입력 필요"로 남는다
          `${target}로 보냈습니다. CLI가 폴더 신뢰 같은 것을 물으면 그 칸에서 고르세요`
        : result.terminal?.pasteError
        ? `세션을 열었지만 첫 요청을 넣지 못했습니다: ${result.terminal.pasteError} — 칸에서 직접 치세요`
        : result.terminal
          ? `${target}로 보냈습니다`
          : `${target} 세션을 만들었습니다(이 스튜디오는 아직 터미널로 첫 요청을 넣지 않습니다)`;
      this.#discardDraft(`prompt:${projectId}`);
      if (result.sendError || (result.terminal?.pasteError && !result.terminal.pasted)) this.#showFailure(message);
      this.#state = { ...this.#state, prompt: undefined, message: shellTaken ? `${message} · 고른 칸에 셸이 있어 칸에는 열지 않았습니다(사이드바에서 Ctrl-b Enter로 엽니다)` : message };
      this.#slotsChanged();
      this.#saveLayout();
      void this.#poll();
    } catch (error) {
      const prompt = this.#state.prompt;
      const why = `보내지 못했습니다: ${messageOf(error)}`;
      this.#showFailure(why);
      this.#state = { ...this.#state, ...(prompt ? { prompt: { ...prompt, sending: false, preview: why } } : { message: why }) };
    }
    this.#scheduleRender();
  }

  /** 새 요청이 실패한 까닭을 화면 전체로 보인다(아래 한 줄에서는 잘린다). 그새 새 요청을 닫고 다른 일을 하면 화면을 덮지 않는다 */
  #showFailure(text: string): void {
    if (this.#state.prompt) this.#state = { ...this.#state, help: true, helpOffset: undefined, helpText: `새 요청을 처리하지 못했습니다\n\n${text}` };
  }

  /**
   * 쓰던 요청 글(#1380)을 입력 칸과 맞춘다. 상태가 바뀔 때마다(#scheduleRender) 부른다.
   * 열린 칸이 처음 어느 글에 붙으면 비어 있을 때 저장한 글로 채운다. 그다음부터는 칸의 글을 저장한다(비우면 지운다).
   * Esc로 닫아도 글은 남긴다(실수로 닫은 것과 버리려는 것을 칸이 구별하지 못한다). 지우려면 Ctrl-u로 비우고, 보내면 지운다
   */
  #syncDrafts(): void {
    if (!this.#draftStore) return;
    const { prompt, plans, fleets } = this.#state;
    const promptProject = prompt?.step === 'request' ? prompt.projects[prompt.projectIndex] : undefined;
    const planForm = plans?.mode === 'new' && plans.form?.step === 'request' && !plans.form.file ? plans.form : undefined;
    const planProject = planForm?.projects[planForm.projectIndex];
    const fleetForm = fleets?.mode === 'new' && fleets.form && !fleets.form.loading ? fleets.form : undefined;
    this.#syncDraft('prompt', prompt && promptProject ? (prompt.sending ? 'hold' : { key: `prompt:${promptProject.id}`, text: prompt.text }) : undefined, (text) => {
      this.#state = { ...this.#state, message: '쓰던 글을 불러왔습니다(Ctrl-u로 지웁니다)', prompt: { ...prompt!, text } };
      this.#schedulePreview(text);
    });
    this.#syncDraft('plan', planForm && planProject ? (planForm.sending ? 'hold' : { key: `plan:${planProject.id}`, text: planForm.text }) : undefined, (text) => {
      this.#state = { ...this.#state, plans: { ...plans!, form: { ...planForm!, text }, note: '쓰던 글을 불러왔습니다(Ctrl-u로 지웁니다)' } };
    });
    this.#syncDraft('fleet', fleetForm ? (fleetForm.sending ? 'hold' : { key: 'fleet', text: fleetForm.request }) : undefined, (text) => {
      this.#state = { ...this.#state, fleets: { ...fleets!, form: { ...fleetForm!, request: text }, note: '쓰던 글을 불러왔습니다(Ctrl-u로 지웁니다)' } };
    });
  }

  #syncDraft(kind: string, current: { key: string; text: string } | 'hold' | undefined, restore: (text: string) => void): void {
    if (current === 'hold') return;
    if (!current) {
      this.#draftApplied.delete(kind);
      return;
    }
    if (this.#draftApplied.get(kind) !== current.key) {
      this.#draftApplied.set(kind, current.key);
      const saved = this.#drafts.get(current.key);
      if (current.text === '' && saved) {
        restore(saved);
        return;
      }
    }
    if (current.text !== (this.#drafts.get(current.key) ?? '')) this.#setDraft(current.key, current.text);
  }

  #setDraft(key: string, text: string): void {
    this.#drafts.delete(key);
    if (text !== '') {
      if (draftFits(text, this.#draftMaxBytes)) {
        this.#drafts.set(key, text);
        while (this.#drafts.size > MAX_DRAFTS) this.#drafts.delete(this.#drafts.keys().next().value as string);
      } else if (!this.#draftWarned) {
        // 너무 긴 글은 남기지 않는다. 앞에 남긴 글이 이 글과 다르니 같이 지웠다
        this.#draftWarned = true;
        this.#state = { ...this.#state, message: `쓴 글이 ${Math.round(this.#draftMaxBytes / 1024)}KiB를 넘어 임시 저장하지 않습니다` };
      }
    }
    this.#draftDirty = true;
    if (this.#draftTimer) return;
    this.#draftTimer = setTimeout(() => {
      this.#draftTimer = undefined;
      this.#flushDrafts();
    }, this.#draftDebounceMs);
  }

  /** 보냈거나 만든 글은 지운다 */
  #discardDraft(key: string): void {
    if (!this.#draftStore || !this.#drafts.has(key)) return;
    this.#setDraft(key, '');
  }

  #flushDrafts(): void {
    clearTimeout(this.#draftTimer);
    this.#draftTimer = undefined;
    if (!this.#draftStore || !this.#draftDirty) return;
    this.#draftDirty = false;
    try {
      this.#draftStore.save(this.#drafts);
    } catch (error) {
      if (this.#draftWarned) return;
      this.#draftWarned = true;
      const text = `쓰던 글을 저장하지 못했습니다: ${messageOf(error)}`;
      if (this.#restored) this.#exitWarning ??= text;
      else this.#say(text);
    }
  }

  #scheduleRender(): void {
    if (!this.#restored) this.#syncDrafts();
    if (this.#frameTimer || this.#restored) return;
    this.#frameTimer = setTimeout(() => {
      this.#frameTimer = undefined;
      this.#render();
    }, FRAME_MS);
  }

  /**
   * 스페이스 화면에 보일 세션에 카드 그림을 단다(처음 보일 때 한 번). 계정에 고른 그림(#890)이 먼저이고,
   * 그다음 AI 이름이나 default로 이름 붙인 그림, 그다음 그림 폴더(세션 id 이름의 그림, 무작위)다
   */
  #ensureSprites(): void {
    if (this.#state.view === 'usage' && !this.#state.fleets) {
      this.#ensureAccountSprites();
      return;
    }
    const shown = this.#spriteItems();
    if (!this.#catalog || shown.length === 0) return;
    const sprites = this.#state.sprites ?? {};
    let added: Record<string, Sprite> | undefined;
    for (const item of shown) {
      if (sprites[item.id] || added?.[item.id]) continue;
      const file = this.#accountSprite(item);
      if (file && this.#catalog.file) {
        const { sprite, warning } = this.#catalog.file(file);
        this.#warnSprite(warning);
        if (sprite) {
          added = { ...added, [item.id]: sprite };
          this.#assignedSprites.add(item.id);
          continue;
        }
      }
      if ((item.backend && sprites[item.backend]) || sprites.default) continue;
      const { sprite, warning } = this.#catalog.pick(item.id);
      this.#warnSprite(warning);
      added = { ...added, [item.id]: sprite ?? defaultSprite(item.backend) };
      this.#assignedSprites.add(item.id);
    }
    if (added) this.#state = { ...this.#state, sprites: { ...sprites, ...added } };
  }

  /** 그림을 그릴 세션: 여러 AI 비교 보기면 그 참가자들(#892), 스페이스 화면이면 그 스페이스의 세션들 */
  #spriteItems(): DeskItem[] {
    const fleets = this.#state.fleets;
    if (fleets) {
      const fleet = fleets.mode === 'detail' ? fleets.fleets.find((entry) => entry.id === fleets.detail) : undefined;
      return (fleet?.members ?? []).map((member) => ({ kind: 'session', id: member.sessionId, title: member.label, projectName: fleet!.projectName, state: 'idle', backend: member.backend, lastActivityAt: fleet!.createdAt, ...(member.accountId ? { accountId: member.accountId } : {}) }));
    }
    return this.#state.view === 'space' ? spaceItems(this.#state) : [];
  }

  /** 세션의 계정에 고른 그림. 계정이 없는 세션은 그 CLI의 기본 계정(id가 CLI 이름)이다 */
  #accountSprite(item: DeskItem): string | undefined {
    const id = item.accountId ?? item.backend;
    return id ? this.#accounts.find((account) => account.id === id)?.sprite : undefined;
  }

  #warnSprite(warning: string | undefined): void {
    if (!warning || this.#spriteWarned.has(warning)) return;
    this.#spriteWarned.add(warning);
    this.#say(warning);
  }

  /** 사용량 화면의 계정 그림(#889): 계정에 적은 그림 파일, 없으면 계정 id로 그림 폴더에서 고른다. 처음 보일 때 한 번 */
  #ensureAccountSprites(): void {
    const sprites = this.#state.sprites ?? {};
    let added: Record<string, Sprite> | undefined;
    for (const account of this.#state.usage?.accounts ?? []) {
      const key = usageSpriteKey(account.id);
      if (sprites[key] || added?.[key]) continue;
      const found = !this.#catalog ? {} : account.sprite && this.#catalog.file ? this.#catalog.file(account.sprite) : this.#catalog.pick(account.id);
      this.#warnSprite(found.warning);
      added = { ...added, [key]: found.sprite ?? sprites[account.backend] ?? sprites.default ?? defaultSprite(account.backend) };
      // 설정 화면에서 계정 그림을 바꾸면 지우고 다시 단다
      this.#assignedSprites.add(key);
    }
    if (added) this.#state = { ...this.#state, sprites: { ...sprites, ...added } };
  }

  /** 스페이스 화면에 움짤이 보이고 창이 포커스를 가졌으면 다음 프레임에 다시 그린다. 아니면 멈춘다(시계도 멈춘다) */
  #scheduleAnimation(): void {
    const state = this.#state;
    const playing =
      this.#animate &&
      !this.#restored &&
      this.#windowFocused &&
      (state.view === 'space' || state.view === 'usage' || state.fleets !== undefined) &&
      !state.help &&
      !state.copy &&
      !state.settings &&
      !state.records &&
      !state.detail &&
      !state.runtime;
    const shown = !playing
      ? []
      : state.fleets
        ? this.#spriteItems().map((item) => spriteFor(item, state.sprites))
        : state.view === 'usage'
          ? (state.usage?.accounts ?? []).map((account) => accountSprite(account, state.sprites))
          : spaceItems(state).map((item) => spriteFor(item, state.sprites));
    const delays = shown.flatMap((sprite) => shortestFrame(sprite) ?? []);
    if (delays.length === 0) {
      clearTimeout(this.#animTimer);
      this.#animTimer = undefined;
      return;
    }
    if (this.#animTimer) return;
    this.#animTimer = setTimeout(
      () => {
        this.#animTimer = undefined;
        this.#state = { ...this.#state, spriteClock: Date.now() - this.#animStart };
        this.#render();
      },
      Math.max(MIN_FRAME_MS, Math.min(...delays)),
    );
    this.#animTimer.unref?.();
  }

  #render(): void {
    if (this.#restored) return;
    this.#ensureSprites();
    const openShells = [...this.#shells].filter(([, shell]) => shell.scriptOpen === true && !shell.ended).map(([id]) => id);
    if (openShells.join() !== (this.#state.openShells ?? []).join()) this.#state = { ...this.#state, openShells };
    const placed = placePanes(this.#size().cols, this.#size().rows, this.#state).panes;
    const views: PaneView[] = this.#state.slots.map((id, slot) => {
      const pane = id ? this.#panes.get(id) : undefined;
      const note = id ? this.#notes.get(id) : undefined;
      // CLI가 커서를 숨겼으면 desk도 그리지 않는다(제 커서를 그리는 TUI에서 엉뚱한 자리에 보이지 않게). 복사 모드에서도 그리지 않는다
      const cursor = pane && !pane.inCopy && !pane.modes().cursorHidden ? { cursor: pane.cursor() } : {};
      const copy = pane?.inCopy ? pane.copyStatus() : undefined;
      const mode = copy ? { mode: `복사 모드 ${copy.line}/${copy.total}줄` } : {};
      const bell = id && this.#bells.has(id) ? { bell: true } : {};
      const shell = id && isShellId(id) ? this.#shells.get(id) : undefined;
      const title = shell ? { title: `셸 · 검증 밖${shell.scriptOpen ? ' · 스크립트에 열림' : ''} · ${basename(shell.dir) || shell.dir}` } : {};
      if (id && isPinId(id)) {
        // 활동 기록 칸(#1411): 터미널 대신 그 에이전트의 활동 기록을 칸 크기에 맞춰 그린다
        const rect = placed.find((entry) => entry.slot === slot)?.rect;
        return { lines: rect ? renderPin(this.#state, id, terminalSize(rect)) : [], title: pinTitle(this.#state, id) };
      }
      return { lines: pane ? pane.lines() : [], ...(pane ? { cols: pane.viewCols } : {}), ...cursor, ...mode, ...bell, ...title, ...(note ? { note } : {}) };
    });
    const frame = renderScreen(this.#state, this.#size(), views);
    // 바뀐 줄만 다시 쓴다. 지원하는 터미널에서는 한 장을 한 번에 바꾼다(동기 출력). 처음 보이는 Kitty 그림은 그 자리 글자보다 먼저 보낸다
    let out = '\x1b[?2026h\x1b[?25l' + (this.#state.kitty?.drain() ?? '');
    frame.lines.forEach((line, row) => {
      if (this.#prevFrame[row] !== line) out += `\x1b[${row + 1};1H${line}`;
    });
    this.#prevFrame = frame.lines;
    if (frame.cursor) out += `\x1b[${frame.cursor.y + 1};${frame.cursor.x + 1}H\x1b[?25h`;
    out += '\x1b[?2026l';
    this.#io.write(out);
    this.#scheduleAnimation();
  }

  #stop(code: number): void {
    this.#restore();
    // 다음에 띄울 때 되살릴 배치(바꿀 때마다 저장했지만 고른 칸은 나갈 때 남긴다)
    this.#saveLayout();
    this.#finish(code);
  }

  #restore(): void {
    if (this.#restored) return;
    this.#restored = true;
    this.#stopInputSource();
    // 정상 종료·SIGTERM·SIGHUP·치명 오류 모두 여기를 지난다: 미룬 저장을 지금 쓴다
    this.#flushDrafts();
    clearInterval(this.#pollTimer);
    clearInterval(this.#clockTimer);
    clearTimeout(this.#agentsRetry);
    this.#agentsAbort?.abort();
    clearInterval(this.#usageTimer);
    clearInterval(this.#activityTimer);
    this.#activityTimer = undefined;
    clearInterval(this.#plansTimer);
    clearTimeout(this.#frameTimer);
    clearTimeout(this.#previewTimer);
    clearTimeout(this.#pendingTimer);
    clearTimeout(this.#resizeTimer);
    clearTimeout(this.#animTimer);
    clearTimeout(this.#fleetTimer);
    this.#stopLoginPoll();
    this.#stopPhonePoll();
    this.#runtimeStream?.abort();
    for (const entry of this.#streams.values()) {
      entry.controller.abort();
      clearTimeout(entry.timer);
    }
    for (const pane of this.#panes.values()) pane.dispose();
    this.#execServer?.close();
    this.#execServer = undefined;
    for (const shell of this.#shells.values()) {
      if (shell.own && !shell.ended) shell.pty?.kill();
      shell.exec?.end();
      shell.cleanup?.();
    }
    this.#keep?.close();
    this.#io.setRaw(false);
    // desk가 보낸 Kitty 그림을 지운 뒤 대체 화면을 나간다
    this.#io.write((this.#state.kitty?.clear() ?? '') + (this.#animate ? FOCUS_OFF : '') + (this.#mouseOn ? MOUSE_OFF : '') + LEAVE_SCREEN);
  }
}

/** 알림을 가리는 상태 이름과 게이트 판정 */
function statusOf(item: DeskItem): { status: string; gate?: string; error?: true } {
  const gate = gateStatus(item)?.label;
  // 오류(샌드박스를 켜지 못함 등, #943)는 권한 대기 같은 기다림에 가려도 따로 알린다
  return { status: agentStatus(item).label, ...(gate ? { gate } : {}), ...(item.state === 'error' ? { error: true as const } : {}) };
}

/** 칸 머리에 적을 까닭 한 줄(줄바꿈을 빼고 줄인다) */
function oneLineReason(text: string): string {
  const line = text.replace(/\s+/g, ' ').trim();
  return [...line].length > 120 ? `${[...line].slice(0, 119).join('')}…` : line;
}

/**
 * 같은 끝을 두 번 알리는가(#959): "검증 통과" 뒤의 "끝남", "끝남" 뒤의 "검증 통과".
 * 판정이 CLI가 쉬기 전에 오기도 하고 뒤에 오기도 한다. 실패·확인 필요 판정은 할 일이 바뀌므로 겹쳐도 알린다
 */
export function repeatsEnd(before: string, now: string): boolean {
  return (before === '검증 통과' && now === '끝남') || (before === '끝남' && now === '검증 통과');
}

/** 알릴 만큼 바뀌었으면 그 문구. 손댈 상태가 먼저, 그다음 게이트 판정, 그다음 작업 끝남이다 */
export function changeOf(before: { status: string; gate?: string; error?: true }, now: { status: string; gate?: string; error?: true }): string | undefined {
  // 오류가 먼저다(#943): 샌드박스를 켜지 못하면 권한 창에 답해도 도구가 막힌다. 무엇을 해야 하는지가 바뀐다
  if (now.error && !before.error) return '오류';
  if (WAITING.includes(now.status) && now.status !== before.status) return now.status;
  if (now.gate && GATE_NOTICE[now.gate] && now.gate !== before.gate) return GATE_NOTICE[now.gate];
  // 끝나고 검증하는 중이면 "끝남"을 내지 않고 판정을 기다린다(#956: "끝남"과 "검증 통과"가 연달아 났다)
  if (before.status === '작업 중' && SETTLED.includes(now.status) && now.gate !== '검증 중') return '끝남';
  return undefined;
}

/** 옛 꼴(X10) 마우스 열. 좌표가 223을 넘으면 이 꼴로는 보낼 수 없다 */
function x10Mouse(button: number, column: number, line: number): string | undefined {
  if (column > 223 || line > 223) return undefined;
  return `\x1b[M${String.fromCharCode(32 + button, 32 + column, 32 + line)}`;
}

/** OSC 알림에 넣을 글: 제어 글자(알림을 일찍 끝내거나 다른 명령이 될 수 있다)를 빼고 줄인다 */
function oscText(text: string): string {
  return [...text.replace(/[\u0000-\u001f\u007f-\u009f]/g, '')].slice(0, 160).join('');
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * desk에 올릴 항목: 세션이 지워져 계획·플릿 기록만 남은 항목(`sessionMissing`)은 열거나 자세히 볼 수 없어 뺀다(열면 "세션을 찾을 수 없습니다"만 났다).
 * 제목·프로젝트 이름은 한 줄로 그리는 자리뿐이라 줄바꿈을 빈칸으로 바꾼다(빠른 전환 줄이 다음 줄로 넘어가 깨졌다)
 */
function openableItems(items: readonly DeskItem[]): DeskItem[] {
  return items.filter((item) => !item.sessionMissing).map((item) => (/[\r\n]/.test(item.title + item.projectName) ? { ...item, title: oneLineText(item.title), projectName: oneLineText(item.projectName) } : item));
}

function oneLineText(text: string): string {
  return text.replace(/\s*[\r\n]+\s*/g, ' ');
}
