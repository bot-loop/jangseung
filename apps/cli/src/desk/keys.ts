/**
 * desk의 키 처리. 상태와 받은 글자로 다음 상태와 할 일(effects)을 돌려주는 순수 함수다 — 네트워크·화면은 desk.ts가 한다.
 *
 * 앞글쇠는 Ctrl-b(tmux·herdr와 같다). 앞글쇠가 없으면 친 글자는 고른 칸의 CLI로 그대로 간다.
 * 앞글쇠 다음: 숫자(칸 고르기), o(다음 칸), ↑↓(사이드바, 앞글쇠가 이어지고 그동안 Ctrl-b는 새 앞글쇠다), Enter(고른 세션을 칸에 열기), n(새 요청), l(칸 수),
 * z(고른 칸 크게 보기), s(사이드바 숨기기), [(복사 모드), ?(도움말), g(설정 화면, #890), f(여러 AI 비교, #892), x(칸 비우기), q(나가기), Ctrl-b(Ctrl-b를 CLI로),
 * p(고른 세션 멈추기), r(멈춘 세션 이어서 작업), ,(고른 세션 이름 바꾸기), c(그냥 셸 칸, #873). 새 요청 입력 중에는 글자가 입력으로 간다.
 * 복사 모드·도움말·확인·이름 입력 중에는 키가 CLI로 가지 않는다(#863, #864).
 * 붙여넣기(bracketed paste 표지 사이)는 앞글쇠를 보지 않고 내용 그대로 칸에 간다(#860). 조각 끝에서 끊긴 이스케이프 열은 다음 조각까지 기다린다.
 * 앞글쇠는 설정(desk.json)으로 바꿀 수 있고(state.prefixKey), 마우스(SGR 열)는 CLI로 보내지 않고 mouse 할 일로 낸다. 칸·사이드바 자리는 desk.ts가 가린다(#874)
 * 스페이스 화면(#887, 앞글쇠 다음 w)에서는 앞글쇠 없이 방향키로 카드를 고르고 Enter로 고른 칸에 연다. Tab은 다음 스페이스, Esc는 칸 화면이다.
 * 스페이스 화면에서 친 글자는 CLI로 가지 않는다(칸이 보이지 않는다)
 * 기록 화면(앞글쇠 다음 h)과 세션 자세히(앞글쇠 다음 i, 스페이스 화면의 i)는 화면 전체를 쓰고, 열려 있는 동안 키는 그 화면으로 간다(#891)
 * 사용량 화면(#889, 앞글쇠 다음 u)에서는 앞글쇠 없이 ↑↓로 계정을 고르고 r로 다시 읽는다. Esc는 연 화면(스페이스·칸)으로 돌아간다.
 * 설정 화면(#890, 앞글쇠 다음 g, 스페이스·사용량 화면에서는 g만)은 그 화면들 위에 열린다. 열려 있으면 키와 붙여넣기는 모두 설정 화면이 받고(settings.ts),
 * Esc로 닫으면 아래 화면으로 돌아간다. 입력 칸이나 창이 없을 때의 u·w는 설정을 닫고 사용량 화면·스페이스 화면으로 간다
 * 작업 나누기 화면(#893, 앞글쇠 다음 t)은 본문 자리에 열린다. 열려 있으면 앞글쇠가 아닌 키와 붙여넣기는 그 화면이 받고(plans.ts),
 * 앞글쇠 다음 다른 화면 키(w·u·g·h·i·e·숫자 …)는 작업 나누기를 닫고 그 일을 한다. 열 때 다른 덮는 화면은 닫는다(덮는 화면은 하나만)
 * 요구사항·문서 화면(#894, 앞글쇠 다음 e, 스페이스 화면에서는 e만)도 본문 전체를 덮는다. 열려 있으면 키와 붙여넣기는 그 화면이 받고(requirements.ts), Esc로 닫는다
 * 여러 AI 비교 화면(#892, 앞글쇠 다음 f, 스페이스·사용량 화면에서는 f만)도 작업 나누기처럼 덮는 화면이다. 앞글쇠가 아닌 키와 붙여넣기는 그 화면이 받고(fleets.ts),
 * 앞글쇠 다음 다른 화면 키는 비교 화면을 닫고 그 일을 한다. 그래서 비교 화면 안의 w(승자)와 앞글쇠 다음 w(카드 화면)는 섞이지 않는다
 * 실행 화면(#895, 앞글쇠 다음 v, 스페이스 화면에서는 v만)도 같은 덮는 화면이다. 앞글쇠가 아닌 키(l·s·G·o·/ …)와 붙여넣기는 그 화면이 받고(runtime.ts),
 * 앞글쇠 다음 다른 화면 키는 실행 화면을 닫고 그 일을 한다. 앞글쇠 다음 v는 닫는다
 * 폴더 열기 화면(#916, 앞글쇠 다음 a, 스페이스 화면에서는 a만, 새 요청의 프로젝트 고르기 끝 줄)도 같은 덮는 화면이다. 경로 입력이라 앞글쇠가 아닌 키와 붙여넣기는
 * 그 화면이 받고(folder.ts), 앞글쇠 다음 다른 화면 키는 폴더 열기를 닫고 그 일을 한다
 * 에이전트 나무 목록(앞글쇠 다음 m, 카드 화면에서는 m만)은 빠른 전환처럼 본문 자리에 열린다. 앞글쇠가 아닌 키는 그 화면이 받고(agent-tree.ts, ↑↓ 고르기, Enter 칸에 열기,
 * Tab 스페이스/전체, Esc·m 닫기), 앞글쇠 다음 다른 화면 키는 목록을 닫고 그 일을 한다
 * 사이드바는 세션 줄 아래에 서브에이전트를 한 줄씩 편다(#1411): 작업 중인 것이 있는 세션은 자동으로, 앞글쇠 다음 →로 모두(←로 접기). ↑↓가 그 줄도 지나고 Enter는 그 서브에이전트의 활동 기록이다.
 * 에이전트 안 화면의 p는 활동 기록을 칸 하나에 고정한다(pinned.ts). 그 칸에는 키와 붙여넣기를 터미널로 보내지 않는다
 * 지금 변경 화면(#924, 앞글쇠 다음 d, 스페이스 화면에서는 d만)도 같은 덮는 화면이다. 앞글쇠가 아닌 키(c 의견, x 해결, S 묶어 넣기 …)와 붙여넣기는
 * 그 화면이 받고(changes.ts), 앞글쇠 다음 다른 화면 키는 지금 변경을 닫고 그 일을 한다. 앞글쇠 다음 d는 닫는다
 * 메모(#1982, 앞글쇠 다음 b)는 어느 화면에서든 그 화면을 닫지 않고 아래 줄에 한 줄 입력을 연다. 열려 있는 동안 키·붙여넣기·마우스는 칸으로 가지 않는다.
 * 앞글쇠를 화면이 받는 곳(설정·기록·세션 자세히·요구사항·도움말·입력 줄·복사 모드)에서는 앞글쇠를 잠시 들고 있다가, b가 아니면 앞글쇠와 그 키를 그 화면에 그대로 넘긴다
 * 한글 입력 상태에서 친 글쇠(ㅜ는 n)는 명령을 기다리는 자리에서만 영문으로 읽는다(readKey, hangul.ts). 글을 쓰는 중인지는 화면마다의 *Writing이 정한다.
 * 글 쓰는 칸, 칸의 CLI로 가는 글자, 붙여넣기는 받은 그대로다
 * 탭(ADR-375, 앞글쇠 다음): T 새 탭, Tab·Shift-Tab 다음·앞 탭, N 이름, < > 옮기기, X 닫기, O 고른 세션을 지금 탭으로. 탭은 스페이스에 딸린다(tabs.ts)
 */
import { openAgentTree, treeKey, type AgentTreeState } from './agent-tree';
import { needsYou, passed, staleFailure } from './cards';
import { changesKey, changesPaste, changesWriting, type ChangesEffect, type ChangesState } from './changes';
import { fleetsKey, fleetsPaste, fleetsWriting, openFleets, type FleetsEffect, type FleetsState } from './fleets';
import { folderKey, folderPaste, folderWriting, openFolder, openFolderHere, type FolderEffect, type FolderState } from './folder';
import { commandLetter, isJoinedHangul } from './hangul';
import { insideKey, openInside, type InsideState } from './inside';
import { isPinId, openPin, pinId, pinKey, type PinState } from './pinned';
import type { KittyImages } from './kitty';
import { isOff, type FeatureId, type FeatureView } from '../features';
import { openPlans, plansKey, plansPaste, plansWriting, type PlansEffect, type PlansState } from './plans';
import { openRecords, recordsKey, type RecordsLoad, type RecordsState } from './records';
import { detailKey, detailWriting, openDetail, type DetailAction, type DetailState } from './session-detail';
import { gridFor, neighborLeaf, presetOf, PRESET_GRIDS, type PaneGrid, type PaneLayout } from './screen';
import { AT_LIMIT, equalizePanes, gatherShells, NARROW, narrowNow, nudge, removePane, splitPane, TOO_MANY_SHELLS } from './splits';
import { openRuntime, runtimeKey, runtimePaste, runtimeWriting, type RuntimeEffect, type RuntimeState } from './runtime';
import { requirementsKey, requirementsPaste, requirementsWriting, type RequirementsEffect, type RequirementsState } from './requirements';
import { openSettings, settingsKey, settingsPaste, settingsWriting, type SettingsEffect, type SettingsState } from './settings';
import { byUrgency, deskSessions, deskSpaces, endedLongAgo, sideAgents, sideSpace, sideTargets, urgencyRank, type PastView, type SideFold } from './sidebar';
import { openSwitcher, switcherKey, switcherPaste, type SwitcherState } from './switcher';
import type { Sprite } from './sprite';
import type { Theme } from './theme';
import { allSlots, allPanes, bringSession, createTab, currentTab, cycleTab, isShellId, moveTab, openSession, renameTab, showSpace, showTab, SLOT_COUNT, type LastTab, type TabMeta, type TabPanes } from './tabs';
import type { DeskAccountLimits, DeskItem, DeskLimits, DeskSpend, PermissionPeekView } from './types';

export { isShellId, SHELL_ID, SLOT_COUNT } from './tabs';

export const PREFIX = '\x02';
const ESC = '\x1b';
const UP = '\x1b[A';
const DOWN = '\x1b[B';
const UP_APP = '\x1bOA';
const DOWN_APP = '\x1bOB';
const RIGHT = '\x1b[C';
const LEFT = '\x1b[D';
const RIGHT_APP = '\x1bOC';
const LEFT_APP = '\x1bOD';
const PAGE_UP = '\x1b[5~';
const PAGE_DOWN = '\x1b[6~';
const PASTE_START = '\x1b[200~';
const PASTE_END = '\x1b[201~';
/** 조각 끝에서 아직 끝나지 않은 이스케이프 열(방향키·붙여넣기 표지·마우스 열의 앞부분) */
const INCOMPLETE_ESCAPE = /^\x1b(\[[0-9;?<=>]*[ -/]*|O)?$/;
/** SGR 마우스 열: 단추;x;y, 끝 글자 M은 누름(휠·끌기 포함), m은 뗌 */
const MOUSE = /^\x1b\[<(\d+);(\d+);(\d+)([Mm])/;
const LAYOUTS: readonly PaneLayout[] = [1, 2, 4];
const SHIFT_TAB = '\x1b[Z';
/** 앞글쇠 다음 칸·탭을 다루는 키(카드·사용량 화면에서 누르면 칸 화면으로 돌아와서 한다) */
const PANE_KEY = /^[1-9ozl[xc\r\nTN<>XO\t|\-HJKLR]$/;
/** 셸 칸 자리에 다른 것을 열려고 할 때의 안내. 셸 칸은 x와 desk 나가기로만 끝낸다 */
/** 도움말을 굴리는 키와 그만큼(#945). 쪽은 넉넉히 잡고 그리는 쪽이 끝에 맞춘다 */
const HELP_PAGE = 10;
const HELP_SCROLL: Record<string, number> = {
  '\x1b[A': -1,
  '\x1bOA': -1,
  k: -1,
  '\x1b[B': 1,
  '\x1bOB': 1,
  j: 1,
  '\x1b[5~': -HELP_PAGE,
  b: -HELP_PAGE,
  '\x1b[6~': HELP_PAGE,
  ' ': HELP_PAGE,
  f: HELP_PAGE,
};

/**
 * 새 요청의 프로젝트 목록과 처음 고를 줄(#945). 등록한 내 프로젝트(folder가 있다)를 앞에, 폴더가 없어진 것(missing)을 그다음, 저장소 예제를 뒤에 둔다.
 * 처음 줄은 사이드바에서 고른 세션의 프로젝트, 없으면 첫 프로젝트다. 폴더가 없는 것은 처음 줄로 고르지 않는다
 */
export function promptProjects<T extends { id: string; name: string; folder?: string; missing?: boolean }>(projects: readonly T[], items: readonly DeskItem[], selected: number): { projects: T[]; index: number } {
  const mine = projects.filter((project) => project.folder);
  const ordered = [...mine.filter((project) => !project.missing), ...mine.filter((project) => project.missing), ...projects.filter((project) => !project.folder)];
  const current = deskSessions(items)[selected]?.projectName;
  const byName = current ? ordered.findIndex((project) => !project.missing && project.name === current) : -1;
  return { projects: ordered, index: byName >= 0 ? byName : Math.max(0, ordered.findIndex((project) => !project.missing)) };
}

export const SHELL_TAKEN = '이 칸에는 셸이 돌고 있습니다. 다른 칸을 고르거나 Ctrl-b x로 셸을 끝낸 뒤 엽니다';

/** 사이드바를 고르는 중의 안내 */
export const BROWSING = '사이드바 고르는 중: ↑↓ 옮기기 · →← 서브에이전트·지난 세션 펴고 접기 · Enter 열기(서브에이전트 줄은 활동 기록) · 다른 글쇠는 Ctrl-b 다음과 같습니다';

export interface PromptState {
  step: 'project' | 'request';
  /** 고를 프로젝트. 프로젝트 고르기의 끝 줄(projects.length)은 "+ 폴더 열기"다(#916) */
  projects: Array<{ id: string; name: string; folder?: string; missing?: boolean }>;
  projectIndex: number;
  /** 고른 프로젝트를 등록에서 뺄지 묻는 중 */
  removing?: boolean;
  /** Docker가 꺼져 있다. 보내기를 막지는 않고 켜라고 알린다 */
  dockerOff?: boolean;
  text: string;
  /** 'rules'(규칙대로), 직접 고를 백엔드, 또는 `백엔드@계정id`(#885) */
  choices: string[];
  choice: number;
  /** 고를 것의 화면 이름(계정을 고를 때 "Codex · 피오"). 없으면 백엔드 이름이다 */
  labels?: Record<string, string>;
  /** 미리보기 한 줄 */
  preview?: string;
  sending?: boolean;
  /** 이 요청의 검증에서 확인 선언의 변경을 받아들인다(#916, ADR-164). Ctrl-t로 켜고 끈다 */
  allowCheckChanges?: boolean;
}

/** 복사 모드. search가 있으면 찾을 글을 쓰는 중이다. 보는 자리와 고른 범위는 칸 해석기(PaneTerminal)가 든다 */
export interface CopyState {
  search?: string;
}

/** 세션 조작을 하기 전에 한 번 묻는다(#864). 멈추면 CLI와 샌드박스가 내려가므로 실수로 누른 키로 하지 않게 한다 */
export interface ConfirmState {
  /** quit은 셸 칸이 남은 채 나가기, close는 살아 있는 셸 칸 끝내기(#873), tab은 무언가 열린 탭 닫기 */
  action: SessionAction | 'quit' | 'close' | 'tab';
  id: string;
  title: string;
}

/** retry: 샌드박스를 켜지 못한(오류) 세션을 다시 켠다(#943). 칸의 CLI는 그대로다 */
export type SessionAction = 'stop' | 'resume' | 'retry';

export type CopyAction = 'enter' | 'up' | 'down' | 'pageUp' | 'pageDown' | 'top' | 'bottom' | 'mark' | 'yank' | 'exit' | 'search' | 'next';

export interface DeskState {
  items: DeskItem[];
  /** 사이드바에서 고른 항목(deskSessions 순서) */
  selected: number;
  /** 고른 탭의 칸 수(나무의 잎 수) */
  layout: number;
  /** 고른 탭의 칸 나누기. 잎 수가 layout과 다르면 layout의 바로 고르는 배치로 본다(gridFor) */
  grid: PaneGrid;
  /** 고른 탭의 칸마다 연 세션 id(칸 순번). 길이는 SLOT_COUNT 이상이고, layout 뒤에는 가려 둔 셸만 남는다 */
  slots: Array<string | undefined>;
  focus: number;
  /** 고른 탭의 id. 화면의 스페이스는 그 탭의 space다 */
  tab: string;
  /** 모든 스페이스의 탭. 배열 차례가 탭 줄의 차례다 */
  tabs: TabMeta[];
  /** 고르지 않은 탭의 칸 */
  parked: Array<{ id: string; panes: TabPanes }>;
  /** 스페이스마다 마지막에 본 탭 */
  lastTab: LastTab[];
  /** 탭 이름을 쓰는 중 */
  tabName?: { id: string; text: string };
  /** 칸 크기 바꾸기 모드(앞글쇠 다음 R). 켜져 있으면 키와 붙여넣기는 칸으로 가지 않는다 */
  resizing?: boolean;
  /** 밖 터미널 크기. desk.ts가 채운다. 나누기와 크기 바꾸기의 최소 크기를 여기서 잰다 */
  size?: { cols: number; rows: number };
  /** 스크립트에 열어 둔 셸 칸 id. desk.ts가 채운다(다른 탭의 셸은 칸 머리가 보이지 않아 맨 위 줄에 센다) */
  openShells?: string[];
  prefix: boolean;
  /** 앞글쇠 뒤 ↑↓로 사이드바를 고르는 중. 이때 다시 누른 Ctrl-b는 칸으로 보내지 않고 새 앞글쇠로 본다(#855) */
  browsing?: boolean;
  /** 사이드바에서 →로 모두 편 세션과 ←로 접은 세션 id(#1411). 둘 다 아니면 작업 중인 서브에이전트가 있을 때만 자동으로 펴진다 */
  sideOpen?: string[];
  sideClosed?: string[];
  /** 사이드바에서 고른 서브에이전트 줄(그 줄이 보이는 동안만 쓴다). 고른 세션 id와 DeskAgent.id */
  sideAgent?: { session: string; agent: string };
  /** 사이드바에서 지난 세션 묶음을 편 스페이스 이름(#1980). 저장하지 않는다 */
  sidePastOpen?: string[];
  /** 사이드바에서 고른 줄이 지난 세션 줄일 때 그 스페이스와 그때 고른 세션 id(고른 세션이 바뀌면 무효) */
  sidePastAt?: { space: string; session: string };
  /** 칸에 고정한 활동 기록(#1411). 칸 id(pin:…)마다. 칸에서 빠지면 지운다. 저장하지 않는다 */
  pins?: Record<string, PinState>;
  prompt?: PromptState;
  message?: string;
  /** 붙여넣기 표지 사이에 있다. sent는 이 붙여넣기의 앞부분을 이미 칸에 보냈는가 */
  pasting?: { sent: boolean };
  /** 조각 끝에서 끊겨 다음 조각을 기다리는 글. 오래 오지 않으면 flushPending으로 그대로 처리한다 */
  pending?: string;
  /** 고른 칸의 복사 모드(#863) */
  copy?: CopyState;
  /** 고른 칸 하나만 크게 본다. 다른 칸의 세션과 통로는 그대로다 */
  zoom?: boolean;
  sidebarHidden?: boolean;
  /** 도움말 화면. ↑↓·j k·PgUp PgDn·Space는 굴리고, 그 밖의 키 하나는 닫기만 한다 */
  help?: boolean;
  /** 도움말 화면에 도움말 대신 보일 글(새 요청이 실패한 까닭 전체) */
  helpText?: string;
  /** 도움말을 굴린 줄 수(#945). 화면 크기에 맞춘 최댓값은 그리는 쪽(desk.ts)이 맞춘다 */
  helpOffset?: number;
  /** 세션 멈추기·이어서 작업을 묻는 중. y나 Enter면 하고, 다른 키면 그만둔다 */
  confirm?: ConfirmState;
  /** 세션 이름을 쓰는 중 */
  rename?: { id: string; text: string };
  /** 메모 한 줄을 쓰는 중(#1982). 다른 화면 위에 열린다 */
  note?: { text: string };
  /** 앞글쇠를 화면이 받는 곳에서 눌렀다. 다음 키가 b면 메모를 열고 아니면 화면에 넘긴다 */
  heldPrefix?: boolean;
  /** 앞글쇠를 누르며 지운 아래 줄 알림. 메모를 열면 되살려 그 화면 글에 담는다 */
  dismissed?: string;
  /** 알린 뒤 아직 보지 않은 세션(사이드바에 !로 보인다, #864). desk.ts가 채우고 지운다 */
  flagged?: string[];
  /** 끝났지만 아직 보지 않은 세션(#922). desk.ts가 채우고, 그 칸을 보면 지운다 */
  unseenDone?: string[];
  /** 빠른 전환 목록(#922, 앞글쇠 다음 Space). 있으면 본문 자리가 이 목록이다 */
  switcher?: SwitcherState;
  /** 에이전트 나무 목록(앞글쇠 다음 m). 있으면 본문 자리가 이 목록이다 */
  tree?: AgentTreeState;
  /** 에이전트 안(#1411, 카드 화면에서 s, 나무에서 서브에이전트 줄 Enter). 있으면 본문 자리가 이 화면이다. 깊이 1은 메인·서브에이전트 카드, 깊이 2는 에이전트 하나의 활동 기록 */
  inside?: InsideState;
  /** 설정한 앞글쇠(없으면 Ctrl-b)와 화면에 보일 이름(#874) */
  prefixKey?: string;
  prefixLabel?: string;
  /** 새 탭과 새 칸을 셸로 시작한다(desk가 켠다) */
  shellFirst?: boolean;
  /** desk가 저절로 연 뒤 아무 글쇠도 가지 않은 셸(첫 화면, 새 탭, 새 칸) */
  freshShells?: readonly string[];
  /** 본문에 칸 대신 스페이스 화면(고른 세션이 든 스페이스의 카드, #887)이나 사용량 화면(계정 카드, #889)을 보인다 */
  view?: 'space' | 'usage';
  /** 사용량 화면을 닫으면 돌아갈 화면(연 곳) */
  usageBack?: 'space';
  /** 사용량 화면에서 고른 계정(usage.accounts 순서) */
  usageSelected?: number;
  /** 계정마다의 사용량 한도. desk가 1분마다 받는다. 없으면 아직 받지 않았다 */
  usage?: UsageState;
  /** 그리는 색(없으면 어두운 팔레트, 24비트 색) */
  theme?: Theme;
  /** 카드 그림: 세션 id, AI 이름(claude-code·codex…), default 차례로 찾는다. 없으면 desk의 기본 그림 */
  sprites?: Readonly<Record<string, Sprite>>;
  /** 세션 id마다의 사용량 한도(카드 막대). 없으면 막대를 그리지 않는다 */
  limits?: Readonly<Record<string, DeskLimits>>;
  /** 세션 id → 지금 권한을 묻는 도구의 내용(ADR-386). 권한이 풀리면 지운다 */
  permissions?: Readonly<Record<string, PermissionPeekView>>;
  /** 움짤 시계(ms, #902). 카드 그림은 이 시각의 프레임을 그린다. 없으면 첫 프레임이다 */
  spriteClock?: number;
  /** 있으면 카드 그림을 Kitty 그래픽으로 그린다(Ghostty·kitty). desk가 보낸 이미지를 들고 있다 */
  kitty?: KittyImages;
  /** 기록 화면(#891): AI별 결과와 토큰 보고서 */
  records?: RecordsState;
  /** 세션 자세히(#891): 체크포인트, 확인·리뷰, 올리기, 지우기 */
  detail?: DetailState;
  /** 설정 화면(#890). 있으면 본문 전체가 설정 화면이다 */
  settings?: SettingsState;
  /** 고른 세션의 실행·미리보기·저장소 화면(#895). 있으면 본문 전체가 이 화면이다 */
  runtime?: RuntimeState;
  /** 여러 AI 비교 화면(#892). 있으면 본문 전체가 비교 화면이다 */
  fleets?: FleetsState;
  /** 작업 나누기 화면(#893). 있으면 본문 자리가 이 화면이다 */
  plans?: PlansState;
  /** 요구사항·문서 화면(#894). 있으면 본문 전체가 그 세션의 요구사항 화면이다 */
  requirements?: RequirementsState;
  /** 폴더 열기 화면(#916). 있으면 본문 전체가 이 화면이다 */
  folder?: FolderState;
  /** 지금 변경 화면(#924). 있으면 본문 전체가 그 세션의 지금 변경이다 */
  changes?: ChangesState;
  /** 서버가 실험 기능을 켜고 떴는가(/api/health, ADR-200). false면 실험 화면(작업 나누기·여러 AI 비교)을 열지 않는다. 모르면 숨기지 않는다 */
  experimental?: boolean;
  /** 켜고 끄는 기능(ADR-383). 있으면 experimental보다 앞선다 */
  features?: readonly FeatureView[];
}

export interface UsageState {
  accounts: DeskAccountLimits[];
  /** 받은 때(ms) */
  receivedAt?: number;
  /** 마지막으로 읽지 못한 까닭(받았던 값은 그대로 둔다) */
  error?: string;
  /** 스튜디오가 알린 까닭(계정 목록 파일을 읽지 못함 등) */
  warning?: string;
  /** 사용량을 알려 주지 않는 스튜디오(옛 서버) */
  unsupported?: boolean;
  /** 오늘·최근 7일 쓴 양(#925). 읽지 못했거나 옛 스튜디오면 없다 */
  spend?: DeskSpend;
}

export type Effect =
  | { type: 'input'; id: string; data: string }
  /** 붙여 넣은 글. part가 없으면 붙여넣기 하나 전체, 있으면 여러 조각으로 온 것의 앞·가운데·끝이다 */
  | { type: 'paste'; id: string; data: string; part?: 'start' | 'middle' | 'end' }
  | { type: 'open'; slot: number; id: string }
  /** 이미 칸에 있는 세션을 다시 골랐다: 터미널이 끝났거나 열지 못했으면 다시 연다 */
  | { type: 'reopen'; id: string }
  /** 탭 닫기. 무언가 열려 있으면 desk가 한 번 묻는다(confirmed면 닫는다) */
  | { type: 'tab-close'; id: string; confirmed?: boolean }
  /** 칸 비우기. 셸 칸이면 칸을 비우는 것은 desk가 정한다(살아 있으면 한 번 묻고, confirmed면 끝낸다) */
  | { type: 'close'; slot: number; id: string; confirmed?: boolean }
  /** 칸 배치가 바뀌었다(칸 수, 크게 보기, 사이드바) */
  | { type: 'layout' }
  /** 크기 모드에서 선을 옮겼다(done이 없으면 화면만 맞추고 알림은 멈춘 뒤에). done: 모드를 끝냈다(저장한다) */
  | { type: 'resize'; done?: true }
  | { type: 'copy'; id: string; action: CopyAction; text?: string }
  /** confirmed: 셸 칸이 남은 채 나가도 된다고 답했다 */
  | { type: 'quit'; confirmed?: boolean }
  /** 고른 칸에 그냥 셸 칸을 연다(#873) */
  /** auto: 사람이 셸을 고른 것이 아니라 새 탭·새 칸이라 연다 */
  | { type: 'shell'; slot: number; tab: string; auto?: true }
  /** 고른 셸 칸을 스크립트(jangseung exec)에 열고 닫는다. 사람의 키로만 만들어진다 */
  | { type: 'scriptOpen'; slot: number; id: string }
  | { type: 'prompt' }
  | { type: 'preview'; text: string }
  | { type: 'submit'; projectId: string; request: string; choice: string; allowCheckChanges?: true }
  | { type: 'project-remove'; id: string; name: string }
  | { type: 'session'; action: SessionAction; id: string }
  | { type: 'rename'; id: string; label: string }
  /** 메모 입력을 열었다(#1982). desk가 이때의 화면과 상태를 떠 둔다 */
  | { type: 'note-open' }
  /** 적은 메모를 남긴다. 세션 CLI에는 아무것도 보내지 않는다 */
  | { type: 'note-save'; text: string }
  /** 사용량을 읽는다(#889). refresh면 스튜디오에 다시 읽기를 청하고, 아니면 받은 지 오래됐을 때만 묻는다 */
  | { type: 'usage'; refresh: boolean }
  /** 마우스(#874). x·y는 화면 좌표(0부터), button은 SGR 단추 값(64·65는 휠), release는 뗌 */
  | { type: 'mouse'; button: number; x: number; y: number; release: boolean }
  /** 기록 화면(#891): open이면 프로젝트 목록과 AI별 결과를 불러오고, load면 그것을 불러온다 */
  | { type: 'records'; open?: true; load?: RecordsLoad }
  /** 세션 자세히(#891)에서 서버에 보낼 일 */
  | { type: 'detail'; action: DetailAction }
  /** 설정 화면을 연다(#890). 계정·규칙은 desk가 받아 채운다 */
  | { type: 'settings-open' }
  /** 설정 화면이 낸 할 일 */
  | { type: 'settings'; effect: SettingsEffect }
  /** 실행 화면을 열었다(#895). desk가 그 세션의 이벤트를 받기 시작한다 */
  | { type: 'runtime-open'; id: string }
  /** 실행 화면이 낸 할 일 */
  | { type: 'runtime'; effect: RuntimeEffect }
  /** 여러 AI 비교 화면을 연다(#892). 목록은 desk가 받아 채운다 */
  | { type: 'fleets-open' }
  /** 비교 화면이 낸 할 일 */
  | { type: 'fleets'; effect: FleetsEffect }
  /** 작업 나누기 화면을 연다(#893). 목록은 desk가 받아 채운다 */
  | { type: 'plans-open' }
  /** 작업 나누기 화면이 낸 할 일 */
  | { type: 'plans'; effect: PlansEffect }
  /** 요구사항·문서 화면을 연다(#894). 요구사항은 desk가 받아 채운다 */
  | { type: 'requirements-open'; id: string; title: string }
  /** 요구사항 화면이 낸 할 일. close는 화면을 닫았다 */
  | { type: 'requirements'; effect: RequirementsEffect | { type: 'close' } }
  /** 폴더 열기 화면이 낸 할 일(#916). 처음 열 때도 홈 목록을 받는 list를 낸다 */
  | { type: 'folder'; effect: FolderEffect }
  /** 지금 변경 화면을 연다(#924). 의견은 desk가 읽어 채우고 변경을 받는다 */
  | { type: 'changes-open'; id: string; title: string }
  /** 지금 변경 화면이 낸 할 일 */
  | { type: 'changes'; effect: ChangesEffect }
  /** 에이전트 안 화면을 열었다(#1411). desk가 그 세션의 활동 기록을 열려 있는 동안 받는다 */
  | { type: 'inside-open'; id: string };

/** 실험 기능을 끈 서버에서 실험 화면 키를 눌렀을 때의 알림(ADR-166·200) */
function experimentalNote(screen: string): string {
  return `${screen}는 실험 기능입니다(JANGSEUNG_EXPERIMENTAL=1로 띄우세요)`;
}

/** 꺼 둔 실험 화면이면 그 까닭. 열어도 되면 없다 */
function closedScreen(state: DeskState, id: FeatureId, screen: string): string | undefined {
  const feature = state.features?.find((entry) => entry.id === id);
  if (!feature) return state.experimental === false ? experimentalNote(screen) : undefined;
  if (!isOff(feature)) return undefined;
  if (feature.locked) return `${screen}는 꺼져 있습니다(${feature.locked}에서 정함)`;
  return feature.on ? `${screen}는 스튜디오를 다시 띄운 뒤에 열립니다(jangseung stop 뒤 jangseung)` : `${screen}는 꺼져 있습니다. 설정(Ctrl-b g)의 기능 탭에서 켭니다`;
}

export function initialState(): DeskState {
  return { items: [], selected: 0, layout: 1, grid: 'pane', slots: Array.from({ length: SLOT_COUNT }, () => undefined), focus: 0, tab: 'first', tabs: [{ id: 'first', space: '' }], parked: [], lastTab: [], prefix: false };
}

/** 지금 앞글쇠 */
function prefixOf(state: DeskState): string {
  return state.prefixKey ?? PREFIX;
}

/** 받은 글자에서 키 하나를 꺼낸다: 방향키 같은 이스케이프 열, 아니면 글자 하나(서로게이트 쌍 포함) */
function nextKey(input: string, at: number): string {
  if (input[at] === ESC) {
    const csi = /^\x1b(\[[0-9;?<=>]*[ -/]*[@-~]|O[@-~])/.exec(input.slice(at));
    if (csi) return csi[0];
    return ESC;
  }
  const code = input.codePointAt(at)!;
  return String.fromCodePoint(code);
}

/** 키 하나. 글을 쓰는 중이 아니면 한글 글쇠를 그 자리의 영문 글쇠로 읽는다. 바뀐 글자도 길이는 같다 */
function readKey(input: string, at: number, writing = false): string {
  const key = nextKey(input, at);
  return writing ? key : commandLetter(key);
}

export function handleInput(start: DeskState, chunk: string, final = false): { state: DeskState; effects: Effect[] } {
  let state: DeskState = start.pending ? { ...start, pending: undefined } : start;
  let input = (start.pending ?? '') + chunk;
  /** 들고 있던 앞글쇠를 화면에 넘기는 자리(다시 들지 않는다) */
  let passAt = -1;
  const effects: Effect[] = [];
  let forward = '';
  const flush = () => {
    const id = state.slots[state.focus];
    if (forward && id) effects.push({ type: 'input', id, data: forward });
    forward = '';
  };

  let at = 0;
  while (at < input.length) {
    if (state.pasting) {
      const end = input.indexOf(PASTE_END, at);
      let content: string;
      if (end >= 0) {
        content = input.slice(at, end);
        at = end + PASTE_END.length;
      } else {
        // 끝 표지의 앞부분으로 끝나면 그만큼은 다음 조각까지 둔다
        const hold = final ? 0 : heldTail(input.slice(at), PASTE_END);
        content = input.slice(at, input.length - hold);
        if (hold) state = { ...state, pending: input.slice(input.length - hold) };
        at = input.length;
      }
      state = pasteContent(state, content, end >= 0, effects);
      continue;
    }
    if (input.startsWith(PASTE_START, at)) {
      flush();
      at += PASTE_START.length;
      // 앞글쇠를 누른 채 붙여 넣었으면 앞글쇠는 버린다
      state = { ...state, prefix: false, browsing: false, heldPrefix: undefined, sidePastAt: undefined, pasting: { sent: false } };
      continue;
    }
    if (!final && input[at] === ESC && INCOMPLETE_ESCAPE.test(input.slice(at))) {
      state = { ...state, pending: input.slice(at) };
      break;
    }
    const mouse = input[at] === ESC ? MOUSE.exec(input.slice(at)) : null;
    if (mouse) {
      flush();
      at += mouse[0].length;
      if (state.note) continue;
      // 묻거나 쓰는 중(도움말·확인·이름·새 요청·설정·요구사항·기록·세션 자세히·작업 나누기·여러 AI 비교·실행)의 마우스는 버린다. 앞글쇠 뒤의 마우스는 앞글쇠를 푼다
      if (state.resizing || state.help || state.confirm || state.rename || state.tabName || state.prompt || state.settings || state.requirements || state.records || state.detail || state.plans || state.fleets || state.runtime || state.folder || state.changes || state.switcher || state.tree || state.inside) continue;
      if (state.prefix) state = { ...state, prefix: false, browsing: false, sidePastAt: undefined, ...(state.message === BROWSING ? { message: undefined } : {}) };
      effects.push({ type: 'mouse', button: Number(mouse[1]), x: Number(mouse[2]) - 1, y: Number(mouse[3]) - 1, release: mouse[4] === 'm' });
      continue;
    }
    if (state.note) {
      const key = nextKey(input, at);
      at += key.length;
      state = noteKey(state, key, effects);
      continue;
    }
    if (state.resizing) {
      // 크기 모드: 앞글쇠는 모드를 끝내고 아래에서 새 앞글쇠로 본다. 그 밖의 키는 모두 여기서 끝난다
      if (input[at] === prefixOf(state)) {
        state = { ...state, resizing: undefined };
        effects.push({ type: 'resize', done: true });
        continue;
      }
      const key = readKey(input, at);
      at += key.length;
      state = resizeKey(state, key, effects);
      continue;
    }
    if (state.heldPrefix) {
      state = { ...state, heldPrefix: undefined };
      if (readKey(input, at) === NOTE_KEY) {
        at += NOTE_KEY.length;
        state = openNote(state, effects);
        continue;
      }
      input = input.slice(0, at) + prefixOf(state) + input.slice(at);
      passAt = at;
      continue;
    }
    if (at !== passAt && input[at] === prefixOf(state) && takesAllKeys(state)) {
      flush();
      state = { ...state, heldPrefix: true, dismissed: undefined };
      at += 1;
      continue;
    }
    if (state.settings) {
      const key = readKey(input, at, settingsWriting(state.settings));
      at += key.length;
      const settings = state.settings;
      const browsing = !settings.form && !settings.picker && !settings.login && !settings.confirm;
      if (browsing && (key === 'u' || key === 'w')) {
        // 설정을 닫고 사용량 화면(u)이나 스페이스 화면(w)으로 간다. 저장하지 않은 규칙이 있으면 Esc처럼 먼저 묻는다
        if (settings.rulesDirty) {
          state = { ...state, settings: settingsKey(settings, ESC).state };
          continue;
        }
        effects.push({ type: 'settings', effect: { type: 'close' } });
        state = { ...state, settings: undefined };
        if (key === 'w') state = { ...state, view: 'space', usageBack: undefined };
        else if (state.view !== 'usage') state = commandKey({ ...state, prefix: true }, 'u', effects);
        continue;
      }
      const result = settingsKey(settings, key);
      state = { ...state, settings: result.state };
      for (const effect of result.effects) effects.push({ type: 'settings', effect });
      continue;
    }
    if (state.requirements) {
      // 요구사항 화면(#894)이 열려 있으면 키는 모두 그 화면이 받는다. 칸으로 가지 않는다
      const key = readKey(input, at, requirementsWriting(state.requirements));
      at += key.length;
      const result = requirementsKey(state.requirements, key);
      state = { ...state, requirements: result.state };
      for (const effect of result.effects) effects.push({ type: 'requirements', effect });
      if (!result.state) effects.push({ type: 'requirements', effect: { type: 'close' } });
      continue;
    }
    if (state.help) {
      // 굴리는 키는 굴리고(#945: 좁은 화면에서 끝까지 보게), 그 밖의 키는 닫는다. 그 키는 다른 데로 보내지 않는다
      const key = readKey(input, at);
      at += key.length;
      const step = HELP_SCROLL[key];
      if (step !== undefined) {
        state = { ...state, helpOffset: Math.max(0, (state.helpOffset ?? 0) + step) };
        continue;
      }
      state = { ...state, help: false, helpOffset: undefined, helpText: undefined };
      continue;
    }
    if (state.records) {
      const key = readKey(input, at);
      at += key.length;
      const next = recordsKey(state.records, key, Date.now());
      state = { ...state, records: next.records };
      if (next.load) effects.push({ type: 'records', load: next.load });
      continue;
    }
    if (state.detail) {
      const key = readKey(input, at, detailWriting(state.detail));
      at += key.length;
      const next = detailKey(state.detail, key);
      state = { ...state, detail: next.detail };
      if (next.action) effects.push({ type: 'detail', action: next.action });
      continue;
    }
    if (state.copy) {
      const key = readKey(input, at, state.copy.search !== undefined);
      at += key.length;
      state = copyKey(state, key, effects);
      continue;
    }
    if (state.confirm) {
      const key = readKey(input, at);
      at += key.length;
      state = confirmKey(state, key, effects);
      continue;
    }
    if (state.rename) {
      const key = nextKey(input, at);
      at += key.length;
      state = renameKey(state, key, effects);
      continue;
    }
    if (state.tabName) {
      const key = nextKey(input, at);
      at += key.length;
      state = tabNameKey(state, key, effects);
      continue;
    }
    if (state.prompt) {
      const key = readKey(input, at, state.prompt.step === 'request' && !state.prompt.removing);
      at += key.length;
      state = promptKey(state, key, effects);
      continue;
    }
    if (state.changes && !state.prefix && input[at] !== prefixOf(state)) {
      // 지금 변경(#924): 앞글쇠가 아닌 키는 모두 그 화면이 받는다. 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at, changesWriting(state.changes));
      at += key.length;
      const result = changesKey(state.changes, key);
      state = { ...state, changes: result.state };
      for (const effect of result.effects) effects.push({ type: 'changes', effect });
      continue;
    }
    if (state.switcher && !state.prefix && input[at] !== prefixOf(state)) {
      // 빠른 전환(#922): 앞글쇠가 아닌 키는 모두 거르기와 고르기다. 앞글쇠 다음 키는 commandKey가 받는다
      const key = nextKey(input, at);
      at += key.length;
      const result = switcherKey(state, key);
      state = { ...state, switcher: result.state };
      if (result.chosen) state = jumpTo(state, result.chosen, effects);
      continue;
    }
    if (state.inside && !state.prefix && input[at] !== prefixOf(state)) {
      // 에이전트 안(#1411): 앞글쇠가 아닌 키는 모두 그 화면이 받는다. 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at);
      at += key.length;
      const result = insideKey(state, key);
      // 방금 한 일의 알림(칸에 고정했다 등)은 다음 키에 지운다
      state = { ...state, inside: result.state ? { ...result.state, note: undefined } : undefined, ...(result.help ? { help: true } : {}) };
      if (result.pin) state = pinActivity(state, result.state!.id, result.pin, effects);
      // 메인 카드에서 Enter: 카드 화면에서 Enter한 것과 같다(고른 칸에 그 세션의 터미널을 연다)
      if (result.terminal) {
        const index = deskSessions(state.items).findIndex((item) => item.id === result.state?.id);
        state = commandKey({ ...state, inside: undefined, ...(index >= 0 ? { selected: index } : {}) }, '\r', effects);
      }
      continue;
    }
    if (state.tree && !state.prefix && input[at] !== prefixOf(state)) {
      // 에이전트 나무 목록: 앞글쇠가 아닌 키는 모두 고르기다. 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at);
      at += key.length;
      const result = treeKey(state, key);
      state = { ...state, tree: result.state, ...(result.help ? { help: true } : {}) };
      if (result.agent && result.chosen) state = openInsideAt(state, result.chosen, result.agent, effects);
      else if (result.chosen) state = jumpTo(state, result.chosen, effects);
      continue;
    }
    if (state.folder && !state.prefix && input[at] !== prefixOf(state)) {
      // 폴더 열기(#916): 앞글쇠가 아닌 키는 모두 경로 입력이다. 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at, folderWriting(state.folder));
      at += key.length;
      const result = folderKey(state.folder, key);
      state = { ...state, folder: result.state };
      for (const effect of result.effects) effects.push({ type: 'folder', effect });
      continue;
    }
    if (state.runtime && !state.prefix && input[at] !== prefixOf(state)) {
      // 실행 화면(#895): 앞글쇠가 아닌 키는 모두 그 화면이 받는다(l 로그, s 서비스, / 찾기 …). 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at, runtimeWriting(state.runtime));
      at += key.length;
      const result = runtimeKey(state.runtime, key);
      state = { ...state, runtime: result.state };
      for (const effect of result.effects) effects.push({ type: 'runtime', effect });
      continue;
    }
    if (state.fleets && !state.prefix && input[at] !== prefixOf(state)) {
      // 여러 AI 비교 화면(#892): 앞글쇠가 아닌 키는 모두 그 화면이 받는다(w는 승자 고르기다). 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at, fleetsWriting(state.fleets));
      at += key.length;
      const result = fleetsKey(state.fleets, key);
      state = { ...state, fleets: result.state };
      for (const effect of result.effects) effects.push({ type: 'fleets', effect });
      continue;
    }
    if (state.plans && !state.prefix && input[at] !== prefixOf(state)) {
      const key = readKey(input, at, plansWriting(state.plans));
      at += key.length;
      const result = plansKey(state.plans, key);
      state = { ...state, plans: result.state };
      for (const effect of result.effects) effects.push({ type: 'plans', effect });
      continue;
    }
    if (state.prefix) {
      const key = readKey(input, at);
      at += key.length;
      state = commandKey(state, key, effects);
      if (!state.prefix && state.dismissed !== undefined) state = { ...state, dismissed: undefined };
      continue;
    }
    if (state.view === 'space' && input[at] !== prefixOf(state)) {
      const key = readKey(input, at);
      at += key.length;
      state = spaceKey(state, key, effects);
      continue;
    }
    if (state.view === 'usage' && input[at] !== prefixOf(state)) {
      const key = readKey(input, at);
      at += key.length;
      state = usageKey(state, key, effects);
      continue;
    }
    if (isPinId(state.slots[state.focus]) && input[at] !== prefixOf(state)) {
      // 활동 기록을 고정한 칸(#1411): 굴리는 키만 받고, 키는 터미널로 보내지 않는다. 앞글쇠 다음 키는 commandKey가 받는다
      const key = readKey(input, at);
      at += key.length;
      const id = state.slots[state.focus]!;
      const pin = state.pins?.[id];
      if (pin) state = { ...state, pins: { ...state.pins, [id]: pinKey(pin, key) } };
      continue;
    }
    const char = input[at]!;
    if (char === prefixOf(state)) {
      flush();
      // 새 앞글쇠는 고른 세션에서 시작한다(지난 세션 줄에 남은 커서를 잇지 않는다)
      state = { ...state, prefix: true, message: undefined, dismissed: state.message, sidePastAt: undefined };
      at += 1;
      continue;
    }
    forward += char;
    at += 1;
  }
  flush();
  return { state: prunePins(state), effects };
}

/** 마우스가 시키는 탭의 일(새 탭·이름·닫기). 화면 상태와 상관없이 앞글쇠 다음 키의 일을 하고 앞글쇠를 남기지 않는다 */
export function tabCommand(state: DeskState, key: 'T' | 'N' | 'X'): { state: DeskState; effects: Effect[] } {
  const effects: Effect[] = [];
  const next = commandKey({ ...state, copy: undefined, heldPrefix: undefined, prefix: true }, key, effects);
  // T·N·X는 어느 갈래로 끝나든 앞글쇠를 푼 상태를 돌려준다
  return { state: prunePins(next), effects };
}

/** 어느 탭의 칸에도 없는 활동 기록 칸의 상태를 지운다 */
export function prunePins(state: DeskState): DeskState {
  const pins = state.pins;
  if (!pins) return state;
  const slots = allSlots(state);
  const kept = Object.entries(pins).filter(([id]) => slots.includes(id));
  if (kept.length === Object.keys(pins).length) return state;
  return { ...state, pins: kept.length ? Object.fromEntries(kept) : undefined };
}

/** 기다리던 글(pending)을 더 기다리지 않고 처리한다: 혼자 온 Esc는 Esc다 */
export function flushPending(state: DeskState): { state: DeskState; effects: Effect[] } {
  if (!state.pending) return { state, effects: [] };
  return handleInput(state, '', true);
}

/** text가 marker의 앞부분으로 끝나면 그 길이 */
function heldTail(text: string, marker: string): number {
  for (let length = Math.min(marker.length - 1, text.length); length > 0; length--) {
    if (text.endsWith(marker.slice(0, length))) return length;
  }
  return 0;
}

function pasteContent(state: DeskState, content: string, ended: boolean, effects: Effect[]): DeskState {
  const pasting = state.pasting!;
  const next: DeskState = ended ? { ...state, pasting: undefined } : { ...state, pasting: { sent: pasting.sent || content.length > 0 } };
  if (state.resizing) return next;
  if (state.note) return { ...next, note: { text: noteAppend(state.note.text, content.replace(/\r\n?|\n/g, ' ').replace(/[\x00-\x1f\x7f]/g, '')) } };
  // 빠른 전환 목록이면 거르기에 넣는다(#922)
  if (state.switcher) return { ...next, switcher: switcherPaste(state.switcher, content) };
  // 에이전트 나무 목록과 에이전트 안은 글을 받지 않는다(칸으로도 가지 않는다)
  if (state.tree || state.inside) return next;
  // 설정 화면이 열려 있으면 그 입력 칸에 넣는다(#890)
  if (state.settings) return { ...next, settings: settingsPaste(state.settings, content) };
  // 비교 화면이 열려 있으면 새 비교의 입력 칸에 넣는다(#892)
  if (state.fleets) return { ...next, fleets: fleetsPaste(state.fleets, content) };
  // 작업 나누기 화면이 열려 있으면 새 계획 요청에 넣는다(#893)
  if (state.plans) return { ...next, plans: plansPaste(state.plans, content) };
  // 요구사항 화면이면 확인 메모 칸에 넣는다(#894)
  if (state.requirements) return { ...next, requirements: requirementsPaste(state.requirements, content) };
  if (state.detail?.resolving) {
    // 리뷰 지적을 닫을 까닭에는 한 줄로 넣는다
    const clean = content.replace(/\r\n?|\n/g, ' ').replace(/[\x00-\x1f\x7f]/g, '');
    return { ...next, detail: { ...state.detail, resolving: { ...state.detail.resolving, text: state.detail.resolving.text + clean } } };
  }
  // 지금 변경(#924)은 의견을 쓰는 중에만 받는다
  if (state.changes) return { ...next, changes: changesPaste(state.changes, content) };
  // 폴더 열기(#916)는 경로 입력 칸에 넣는다
  if (state.folder) {
    const result = folderPaste(state.folder, content);
    for (const effect of result.effects) effects.push({ type: 'folder', effect });
    return { ...next, folder: result.state };
  }
  // 실행 화면(#895)은 로그에서 찾는 글을 쓰는 중일 때만 받는다
  if (state.runtime) return { ...next, runtime: runtimePaste(state.runtime, content) };
  // 복사 모드나 도움말·기록 화면·세션 자세히를 보는 중, 세션 조작을 묻는 중, 스페이스·사용량 화면에서 붙여 넣은 글은 CLI로 보내지 않는다
  if (state.copy || state.help || state.confirm || state.requirements || state.records || state.detail || (state.view !== undefined && !state.rename && !state.tabName && !state.prompt)) return next;
  if (state.tabName) {
    // 탭 이름에는 한 줄로 넣는다
    const clean = content.replace(/\r\n?|\n/g, ' ').replace(/[\x00-\x1f\x7f]/g, '');
    return { ...next, tabName: { ...state.tabName, text: noteAppend(state.tabName.text, clean) } };
  }
  if (state.rename) {
    // 이름에는 한 줄로 넣는다
    const clean = content.replace(/\r\n?|\n/g, ' ').replace(/[\x00-\x1f\x7f]/g, '');
    return { ...next, rename: { ...state.rename, text: state.rename.text + clean } };
  }
  if (state.prompt) {
    // 요청 글에는 한 줄로 넣는다: 줄바꿈은 빈칸, 다른 제어 글자는 버린다
    const clean = content.replace(/\r\n?|\n/g, ' ').replace(/[\x00-\x1f\x7f]/g, '');
    if (!clean) return next;
    const text = state.prompt.text + clean;
    const last = effects.findIndex((effect) => effect.type === 'preview');
    if (last >= 0) effects.splice(last, 1);
    effects.push({ type: 'preview', text });
    return { ...next, prompt: { ...state.prompt, text } };
  }
  const id = state.slots[state.focus];
  if (!id) return next;
  // 활동 기록 칸에는 터미널이 없다(#1411)
  if (isPinId(id)) return next;
  const part = pasting.sent ? (ended ? 'end' : 'middle') : ended ? undefined : 'start';
  if (content || part === 'end') effects.push({ type: 'paste', id, data: content, ...(part ? { part } : {}) });
  return next;
}

/** 안쪽 CLI가 응용 커서 키 모드(DECCKM)를 켰으면 방향키·Home·End를 그 꼴(SS3)로 바꾼다 */
export function toInnerKeys(data: string, modes: { appCursor: boolean }): string {
  return modes.appCursor ? data.replace(/\x1b\[([ABCDHF])/g, '\x1bO$1') : data;
}

/** 칸에 넣을 붙여넣기. CLI가 bracketed paste를 켰을 때만 표지로 감싼다. 내용 안의 표지는 지워 붙여넣기를 일찍 끝내지 못하게 한다 */
export function pasteFor(effect: Extract<Effect, { type: 'paste' }>, bracketed: boolean): string {
  const clean = effect.data.split(PASTE_END).join('').split(PASTE_START).join('');
  if (!bracketed) return clean;
  const head = effect.part === undefined || effect.part === 'start' ? PASTE_START : '';
  const tail = effect.part === undefined || effect.part === 'end' ? PASTE_END : '';
  return head + clean + tail;
}

/** 목록을 새로 받았을 때 고르던 세션의 새 순번. 세션이 사라졌으면 같은 자리(범위 안)다 */
export function reselect(before: readonly DeskItem[], selected: number, after: readonly DeskItem[]): number {
  const id = deskSessions(before)[selected]?.id;
  const sessions = deskSessions(after);
  const index = id === undefined ? -1 : sessions.findIndex((entry) => entry.id === id);
  if (index >= 0) return index;
  return Math.max(0, Math.min(selected, sessions.length - 1));
}

/** 메모를 여는 키(#1982, 앞글쇠 다음) */
const NOTE_KEY = 'b';
/** 입력 칸의 상한. 넘는 붙여넣기는 통째로 받지 않는다: 중간에서 자르면 잘린 비밀값이 가려지지 않는다 */
const MAX_NOTE_INPUT = 64 * 1024;

function noteAppend(text: string, more: string): string {
  return text.length + more.length > MAX_NOTE_INPUT ? text : text + more;
}

/** 앞글쇠까지 화면이 받는 곳 */
function takesAllKeys(state: DeskState): boolean {
  return Boolean(state.settings || state.requirements || state.records || state.detail || state.help || state.copy || state.confirm || state.rename || state.tabName || state.prompt);
}

/** 보던 화면은 그대로 두고 메모 입력을 연다 */
function openNote(state: DeskState, effects: Effect[]): DeskState {
  effects.push({ type: 'note-open' });
  const message = state.message === undefined || state.message === BROWSING ? state.dismissed : state.message;
  return { ...state, note: { text: '' }, prefix: false, browsing: false, sidePastAt: undefined, dismissed: undefined, message };
}

function noteKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const note = state.note!;
  if (key === ESC || key === '\x03') return { ...state, note: undefined, message: '메모를 남기지 않았습니다' };
  if (key === '\r') {
    const text = note.text.trim();
    if (!text) return state;
    effects.push({ type: 'note-save', text });
    return { ...state, note: undefined };
  }
  if (key === '\x7f' || key === '\b') return { ...state, note: { text: [...note.text].slice(0, -1).join('') } };
  if (key === '\x15') return { ...state, note: { text: '' } };
  if (key.startsWith(ESC)) return state;
  const char = key === '\n' ? ' ' : key;
  if (char.codePointAt(0)! < 32) return state;
  return { ...state, note: { text: noteAppend(note.text, char) } };
}

const RESIZE_KEYS: Readonly<Record<string, 'left' | 'right' | 'up' | 'down'>> = {
  h: 'left', [LEFT]: 'left', [LEFT_APP]: 'left',
  l: 'right', [RIGHT]: 'right', [RIGHT_APP]: 'right',
  k: 'up', [UP]: 'up', [UP_APP]: 'up',
  j: 'down', [DOWN]: 'down', [DOWN_APP]: 'down',
};

function resizeKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  if (key === '\r' || key === '\n' || key === ESC || key === '\x03') {
    effects.push({ type: 'resize', done: true });
    return { ...state, resizing: undefined, message: undefined };
  }
  if (key === '=') {
    const even = equalizePanes(state);
    if ('error' in even) return { ...state, message: even.error };
    effects.push({ type: 'resize' });
    return { ...even.state, message: undefined };
  }
  const toward = RESIZE_KEYS[key];
  if (!toward) return state;
  const moved = nudge(state, toward);
  if (!moved) return { ...state, message: toward === 'left' || toward === 'right' ? '좌우로 나눈 선이 없습니다' : '위아래로 나눈 선이 없습니다' };
  effects.push({ type: 'resize' });
  return { ...moved.state, message: moved.blocked ? AT_LIMIT : undefined };
}

/** 고른 칸을 바꾼다. 크게 보거나 좁아서 하나만 보이면 새 칸의 크기를 알려야 한다 */
function focusPane(state: DeskState, done: DeskState, slot: number, effects: Effect[]): DeskState {
  if (slot !== state.focus && (state.zoom || narrowNow(state))) effects.push({ type: 'layout' });
  return { ...done, focus: slot };
}

function commandKey(start: DeskState, key: string, effects: Effect[]): DeskState {
  let state = start;
  // 글쇠 하나로 읽을 수 없는 한글은 아무것도 하지 않는다(덮는 화면도 닫지 않는다)
  if (isJoinedHangul(key)) return { ...state, prefix: false, browsing: false, sidePastAt: undefined, message: `합쳐진 한글 ‹${key}›: 아무것도 하지 않았습니다. 글쇠를 하나만 누르거나 영문으로 바꿔 다시 누릅니다` };
  // 메모는 덮는 화면을 닫지 않는다(그때의 화면을 남긴다)
  if (key === NOTE_KEY) return openNote(state, effects);
  // 사이드바를 고르거나 고른 줄에 답하는 키가 아니면 지난 세션 줄에서 벗어난 것이다
  if (state.sidePastAt && ![UP, UP_APP, DOWN, DOWN_APP, LEFT, LEFT_APP, RIGHT, RIGHT_APP, '\r', '\n', 'p', 'r', ',', prefixOf(state)].includes(key)) state = { ...state, sidePastAt: undefined };
  if (state.plans && key !== 't' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 작업 나누기를 닫고 한다(#893)
    effects.push({ type: 'plans', effect: { type: 'close' } });
    state = { ...state, plans: undefined };
  }
  if (state.fleets && key !== 'f' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 여러 AI 비교를 닫고 한다(#892). 앞글쇠 다음 w는 승자가 아니라 카드 화면이다
    effects.push({ type: 'fleets', effect: { type: 'close' } });
    state = { ...state, fleets: undefined };
  }
  if (state.folder && key !== 'a' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 폴더 열기를 닫고 한다(#916)
    state = { ...state, folder: undefined };
  }
  if (state.changes && key !== 'd' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 지금 변경을 닫고 한다(#924)
    effects.push({ type: 'changes', effect: { type: 'close' } });
    state = { ...state, changes: undefined };
  }
  if (state.runtime && key !== 'v' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 실행 화면을 닫고 한다(#895). 앞글쇠 다음 s·l·o는 실행 화면의 키가 아니라 desk의 키다
    effects.push({ type: 'runtime', effect: { type: 'close' } });
    state = { ...state, runtime: undefined };
  }
  if (state.switcher && key !== ' ' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 빠른 전환을 닫고 한다(#922)
    state = { ...state, switcher: undefined };
  }
  if (state.inside && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 에이전트 안을 닫고 한다(#1411)
    state = { ...state, inside: undefined };
  }
  if (state.tree && key !== 'm' && key !== '?' && key !== ESC && key !== prefixOf(state)) {
    // 다른 화면이나 칸을 다루는 키는 에이전트 나무 목록을 닫고 한다
    state = { ...state, tree: undefined };
  }
  if (key === 'm') {
    const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
    // 같은 키는 닫는다
    if (state.tree) return { ...done, tree: undefined };
    // 덮는 화면은 하나만 둔다
    if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
    if (state.fleets) effects.push({ type: 'fleets', effect: { type: 'close' } });
    if (state.runtime) effects.push({ type: 'runtime', effect: { type: 'close' } });
    return { ...done, tree: openAgentTree(), switcher: undefined, prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, fleets: undefined, runtime: undefined, folder: undefined, changes: undefined };
  }
  if (key === ' ') {
    const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
    if (state.switcher) return { ...done, switcher: undefined };
    // 덮는 화면은 하나만 둔다
    if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
    if (state.fleets) effects.push({ type: 'fleets', effect: { type: 'close' } });
    if (state.runtime) effects.push({ type: 'runtime', effect: { type: 'close' } });
    return { ...done, switcher: openSwitcher(state), prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, fleets: undefined, runtime: undefined, folder: undefined };
  }
  if (key === 'j') {
    const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
    const next = nextWaiting(state);
    if (!next) return { ...done, message: '기다리는 세션이 없습니다(손댈 것·오류·안 본 끝남·알림이 없습니다)' };
    return jumpTo(done, next, effects);
  }
  if (key === 'a') {
    const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
    // 같은 키는 닫는다
    if (state.folder) return { ...done, folder: undefined };
    return openFolderScreen(done, effects);
  }
  if (key === 't') {
    const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
    if (state.plans) {
      effects.push({ type: 'plans', effect: { type: 'close' } });
      return { ...done, plans: undefined };
    }
    const closed = closedScreen(state, 'plans', '작업 나누기');
    if (closed) return { ...done, message: closed };
    effects.push({ type: 'plans-open' });
    // 덮는 화면은 하나만 둔다
    return { ...done, plans: openPlans(), prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, fleets: undefined, folder: undefined, changes: undefined };
  }
  if (key === 'f') {
    const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
    if (state.fleets) {
      effects.push({ type: 'fleets', effect: { type: 'close' } });
      return { ...done, fleets: undefined };
    }
    const closed = closedScreen(state, 'compare', '여러 AI 비교');
    if (closed) return { ...done, message: closed };
    if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
    // 바로 연다(이어서 친 키가 비교 화면으로 가게). 목록은 desk가 받아 채운다. 덮는 화면은 하나만 둔다
    effects.push({ type: 'fleets-open' });
    return { ...done, fleets: openFleets(), prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, folder: undefined, changes: undefined };
  }
  const done = { ...state, prefix: false, browsing: false, ...(state.message === BROWSING ? { message: undefined } : {}) };
  const sessions = deskSessions(state.items);
  if (key === prefixOf(state)) {
    // 사이드바를 고르다가 습관대로 다시 누른 Ctrl-b는 새 앞글쇠다. 칸으로 보내면 다음 글자가 CLI 입력이 된다
    if (state.browsing) return { ...state, prefix: true, browsing: false, message: undefined };
    const id = state.slots[state.focus];
    if (isPinId(id)) return { ...done, message: '활동 기록 칸에는 글쇠를 보내지 않습니다' };
    if (id) effects.push({ type: 'input', id, data: key });
    return done;
  }
  if (key === 'w') return state.view === 'space' ? leaveCards(done, effects) : { ...openCards(done, state.browsing === true), view: 'space' };
  if (key === 'u') {
    if (state.view === 'usage') return closeUsage(done);
    effects.push({ type: 'usage', refresh: false });
    return { ...done, view: 'usage', usageBack: state.view === 'space' ? 'space' : undefined };
  }
  // 칸을 다루는 키는 칸 화면으로 돌아와서 한다. 카드 화면을 닫으면 고른 세션의 스페이스로 간다(ADR-375).
  // Enter(여는 길이 스페이스를 고른다)와 O(지금 탭으로 가져온다)는 탭을 옮기지 않고 닫는다
  if (state.view !== undefined && (PANE_KEY.test(key) || key === SHIFT_TAB)) {
    const stays = key === '\r' || key === '\n' || key === 'O' || state.view !== 'space';
    return commandKey(stays ? { ...state, view: undefined } : leaveCards(state, effects), key, effects);
  }
  if (key === 'T') {
    const made = createTab(state, currentTab(state).space);
    if ('error' in made) return { ...done, message: made.error };
    effects.push({ type: 'layout' });
    if (state.shellFirst) effects.push({ type: 'shell', slot: 0, tab: made.id, auto: true });
    return showTab({ ...made.state, prefix: false, browsing: false, message: done.message }, made.id);
  }
  if (key === '\t' || key === SHIFT_TAB || key === '<' || key === '>') {
    const next = key === '\t' ? cycleTab(done, 1) : key === SHIFT_TAB ? cycleTab(done, -1) : moveTab(done, key === '<' ? -1 : 1);
    if (next !== done) effects.push({ type: 'layout' });
    return next;
  }
  if (key === 'N') return { ...done, tabName: { id: state.tab, text: currentTab(state).name ?? '' } };
  if (key === 'X') {
    effects.push({ type: 'tab-close', id: state.tab });
    return done;
  }
  if (key === 'O') {
    const item = sessions[state.selected];
    if (!item) return { ...done, message: '사이드바에 고를 세션이 없습니다' };
    const brought = bringSession(done, item.id);
    if (brought.result === 'full') return { ...done, message: SHELL_TAKEN };
    if (brought.result === 'already') effects.push({ type: 'reopen', id: item.id });
    else effects.push({ type: 'open', slot: brought.state.focus, id: item.id });
    return brought.state;
  }
  if (/^[1-9]$/.test(key)) {
    const slot = Number(key) - 1;
    return slot >= state.layout ? done : focusPane(state, done, slot, effects);
  }
  if (key === 'o') return state.layout < 2 ? done : focusPane(state, done, (state.focus + 1) % state.layout, effects);
  if (key === 'H' || key === 'J' || key === 'K' || key === 'L') {
    const slot = neighborLeaf(gridFor(state.layout, state.grid), state.focus, ({ H: 'left', J: 'down', K: 'up', L: 'right' } as const)[key]);
    return slot === undefined ? done : focusPane(state, done, slot, effects);
  }
  // 셸을 여는 중(같은 입력 조각의 앞 키)에 칸 순번을 바꾸면 셸이 다른 칸에 열린다
  if ((key === '|' || key === '-' || key === 'l' || (key === 'x' && !state.slots[state.focus])) && effects.some((effect) => effect.type === 'shell' && effect.tab === state.tab)) {
    return { ...done, message: '셸을 여는 중이라 칸 배치를 바꾸지 않았습니다. 다시 누릅니다' };
  }
  if (key === '|' || key === '-') {
    const split = splitPane(done, key === '|' ? 'row' : 'col');
    if ('error' in split) return { ...done, message: narrowNow(state) ? `${NARROW} 보이는 중이라 나누지 않았습니다` : split.error };
    effects.push({ type: 'layout' });
    // 가려 둔 셸이 새 칸에 나왔으면 그것을 쓴다
    if (state.shellFirst && split.state.slots[split.state.focus] === undefined) effects.push({ type: 'shell', slot: split.state.focus, tab: state.tab, auto: true });
    return split.state;
  }
  if (key === 'R') {
    if (state.layout < 2) return { ...done, message: '칸이 하나라 바꿀 크기가 없습니다. | 나 - 로 나눈 뒤 씁니다' };
    if (narrowNow({ ...state, zoom: false })) return { ...done, message: `${NARROW} 보이는 중이라 크기를 바꾸지 않습니다. 터미널을 넓힙니다` };
    if (state.zoom) effects.push({ type: 'layout' });
    return { ...done, resizing: true, zoom: false, message: undefined };
  }
  if (key === 'z') {
    effects.push({ type: 'layout' });
    return { ...done, zoom: !state.zoom };
  }
  if (key === 's') {
    effects.push({ type: 'layout' });
    return { ...done, sidebarHidden: !state.sidebarHidden };
  }
  if (key === '?') return { ...done, help: true };
  if (key === 'h') {
    // 프로젝트 목록과 결과는 desk가 불러와 채운다. 그동안도 키는 기록 화면으로 간다
    effects.push({ type: 'records', open: true });
    return { ...done, records: openRecords([], sessions[state.selected]?.projectName) };
  }
  if (key === 'i') {
    const item = sessions[state.selected];
    if (!item) return { ...done, message: '사이드바에 고를 세션이 없습니다' };
    effects.push({ type: 'detail', action: { kind: 'load' } });
    return { ...done, detail: openDetail(item) };
  }
  if (key === 'g') {
    // 바로 연다(이어서 친 키가 설정 화면으로 가게). 설정 값·계정·규칙은 desk가 채운다
    effects.push({ type: 'settings-open' });
    return { ...done, settings: openSettings({ config: {}, sprites: [] }), prompt: undefined };
  }
  if (key === 'v') {
    // 칸 화면이면 고른 칸의 세션, 아니면(스페이스 화면·사이드바) 고른 세션
    const slot = state.view === undefined ? state.slots[state.focus] : undefined;
    const target = (slot && !isShellId(slot) ? sessions.find((entry) => entry.id === slot) : undefined) ?? sessions[state.selected];
    if (state.runtime) {
      // 같은 키는 닫는다
      effects.push({ type: 'runtime', effect: { type: 'close' } });
      return { ...done, runtime: undefined };
    }
    if (!target) return { ...done, message: '실행 화면을 열 세션이 없습니다' };
    // 덮는 화면은 하나만 둔다
    if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
    if (state.fleets) effects.push({ type: 'fleets', effect: { type: 'close' } });
    effects.push({ type: 'runtime-open', id: target.id });
    return { ...done, runtime: openRuntime(target.id, target.title), prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, fleets: undefined, folder: undefined, changes: undefined };
  }
  if (key === 'd') {
    if (state.changes) {
      // 같은 키는 닫는다
      effects.push({ type: 'changes', effect: { type: 'close' } });
      return { ...done, changes: undefined };
    }
    // 지금 변경(#924): 칸 화면이면 고른 칸의 세션, 아니면(스페이스 화면·사이드바) 고른 세션
    const focused = state.view === undefined ? state.slots[state.focus] : undefined;
    const item = (focused && !isShellId(focused) ? sessions.find((entry) => entry.id === focused) : undefined) ?? sessions[state.selected];
    if (!item) return { ...done, message: '지금 변경을 볼 세션이 없습니다' };
    // 덮는 화면은 하나만 둔다
    if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
    if (state.fleets) effects.push({ type: 'fleets', effect: { type: 'close' } });
    if (state.runtime) effects.push({ type: 'runtime', effect: { type: 'close' } });
    effects.push({ type: 'changes-open', id: item.id, title: item.title });
    return { ...done, prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, fleets: undefined, runtime: undefined, folder: undefined };
  }
  if (key === 'e') {
    // 요구사항·문서(#894): 카드·사용량 화면이면 고른 카드의 세션, 칸 화면이면 고른 칸의 세션(셸·빈 칸이면 사이드바에서 고른 세션)
    const focused = state.view === undefined ? state.slots[state.focus] : undefined;
    const item = (focused && !isShellId(focused) ? sessions.find((entry) => entry.id === focused) : undefined) ?? sessions[state.selected];
    if (!item) return { ...done, message: '요구사항을 볼 세션이 없습니다' };
    effects.push({ type: 'requirements-open', id: item.id, title: item.title });
    return done;
  }
  if (key === '[') {
    const id = state.slots[state.focus];
    if (!id) return { ...done, message: '빈 칸에는 복사 모드가 없습니다' };
    if (isPinId(id)) return { ...done, message: '활동 기록 칸에는 복사 모드가 없습니다(↑↓로 굴립니다)' };
    effects.push({ type: 'copy', id, action: 'enter' });
    return { ...done, copy: {} };
  }
  if (key === UP || key === UP_APP) return sideMove(state, -1);
  if (key === DOWN || key === DOWN_APP) return sideMove(state, 1);
  if (key === RIGHT || key === RIGHT_APP) return sideFold(state, true);
  if (key === LEFT || key === LEFT_APP) return sideFold(state, false);
  if (key === '\r' || key === '\n') {
    const space = sidePastOf(state);
    // 지난 세션 줄의 Enter는 펴고 접는다
    if (space !== undefined) return setSidePast(state, space, !state.sidePastOpen?.includes(space));
    const item = sessions[state.selected];
    if (!item) return done;
    // 사이드바에서 서브에이전트 줄을 골랐으면 그 활동 기록으로 간다. 세션 줄의 Enter는 그대로 칸에 연다
    const agent = sideAgentOf(state);
    if (agent) return openInsideAt(done, item.id, agent, effects);
    return openInTab(done, item.id, 'focus', effects);
  }
  if (key === 'n') {
    effects.push({ type: 'prompt' });
    return done;
  }
  if (key === 'l') {
    // 직접 나눈 배치에서는 4칸으로 간다
    const preset = presetOf(gridFor(state.layout, state.grid));
    const layout = preset === undefined ? 4 : LAYOUTS[(LAYOUTS.indexOf(preset) + 1) % LAYOUTS.length]!;
    // 줄어든 배치 밖의 세션 칸은 비운다(세션은 계속 돈다). 셸 칸은 가려 두고 셸도 계속 돈다: 칸 수를 다시 늘리면 그 자리에 보인다
    const gathered = gatherShells(state.slots);
    if (!gathered) return { ...done, message: TOO_MANY_SHELLS };
    const slots = gathered.map((id, slot) => (slot < layout || isShellId(id) ? id : undefined));
    effects.push({ type: 'layout' });
    return { ...done, layout, grid: PRESET_GRIDS[layout], slots, focus: Math.min(state.focus, layout - 1), zoom: false };
  }
  if (key === 'x') {
    const id = state.slots[state.focus];
    if (!id) {
      // 빈 칸에서 한 번 더 누르면 칸을 없앤다. 칸이 하나면 그대로다
      const removed = removePane(done);
      if (!removed) return done;
      effects.push({ type: 'layout' });
      return removed;
    }
    // 셸 칸은 비우면 셸이 끝난다. 살아 있는지는 desk가 알아 한 번 묻는다
    if (isShellId(id)) {
      effects.push({ type: 'close', slot: state.focus, id });
      return done;
    }
    const slots = [...state.slots];
    slots[state.focus] = undefined;
    effects.push({ type: 'close', slot: state.focus, id });
    return { ...done, slots };
  }
  if (key === 'q') {
    effects.push({ type: 'quit' });
    return done;
  }
  if (key === 'c') {
    // 셸 칸에서 누르면 새 탭의 셸이다
    if (isShellId(state.slots[state.focus])) return state.shellFirst ? commandKey(state, 'T', effects) : { ...done, message: SHELL_TAKEN };
    effects.push({ type: 'shell', slot: state.focus, tab: state.tab });
    return done;
  }
  if (key === 'k') {
    const id = state.slots[state.focus];
    if (!id || !isShellId(id)) return { ...done, message: '셸 칸에서만 씁니다(Ctrl-b c로 연 칸을 고르세요). 에이전트 세션 칸은 스크립트에 열지 않습니다' };
    effects.push({ type: 'scriptOpen', slot: state.focus, id });
    return done;
  }
  if (key === 'p' || key === 'r' || key === ',') {
    // 멈추기와 이어서는 보고 있는 칸의 세션에 듣는다. 칸에 세션이 없거나 칸 화면이 아니면 사이드바에서 고른 세션이다
    const slot = key !== ',' && state.view === undefined ? state.slots[state.focus] : undefined;
    const shown = slot !== undefined && !isShellId(slot) && !isPinId(slot) ? slot : undefined;
    // 지난 세션 줄에 서 있으면 화면에 고른 것으로 보이지 않는 세션을 건드리지 않는다
    if (shown === undefined && sidePastOf(state) !== undefined) return { ...done, message: '세션 줄을 고른 뒤에 누릅니다(지난 세션 줄은 →나 Enter로 폅니다)' };
    const item = shown === undefined ? sessions[state.selected] : sessions.find((entry) => entry.id === shown);
    if (!item) return { ...done, message: shown === undefined ? '사이드바에 고를 세션이 없습니다' : '이 칸의 세션이 목록에 없습니다' };
    if (key === ',') return { ...done, rename: { id: item.id, text: '' } };
    if (key === 'p' && item.state === 'stopped') return { ...done, message: '이미 멈춘 세션입니다(Ctrl-b r로 이어서 작업합니다)' };
    if (key === 'r' && item.state === 'error') return { ...done, confirm: { action: 'retry', id: item.id, title: item.title } };
    if (key === 'r' && item.state !== 'stopped') return { ...done, message: '멈춘 세션은 이어서 작업하고, 켜지 못한(오류) 세션은 다시 켭니다. 이 세션은 둘 다 아닙니다' };
    return { ...done, confirm: { action: key === 'p' ? 'stop' : 'resume', id: item.id, title: item.title } };
  }
  if (key === ESC) return done;
  return { ...done, message: 'Ctrl-b 다음 키는 Ctrl-b ? 도움말에 있습니다' };
}

/**
 * 다음에 볼 세션(#922, 앞글쇠 다음 j): 손댈 것·오류·안 본 끝남, 그다음 알린 뒤 보지 않은 세션을 급한 순으로 고른다.
 * 고른 칸이 그 가운데 하나면 그다음 것이다(다시 누르면 돈다)
 */
function nextWaiting(state: DeskState, now = Date.now()): string | undefined {
  const unseen = new Set(state.unseenDone ?? []);
  const flagged = new Set(state.flagged ?? []);
  // 7일 넘게 지난 실패는 확인 필요와 같이 건너뛴다(표시해 둔 것은 간다)
  const candidates = byUrgency(deskSessions(state.items), unseen).filter((item) => flagged.has(item.id) || (unseen.has(item.id) && passed(item)) || (urgencyRank(item, unseen.has(item.id)) >= 2 && !staleFailure(item, now)));
  if (candidates.length === 0) return undefined;
  const current = state.focus < state.layout ? state.slots[state.focus] : undefined;
  const at = candidates.findIndex((item) => item.id === current);
  return candidates[(at + 1) % candidates.length]!.id;
}

/** 사이드바가 펴고 접는 상태 */
export function sideFoldOf(state: Pick<DeskState, 'sideOpen' | 'sideClosed' | 'sidePastOpen'>): SideFold {
  return { ...(state.sideOpen ? { open: state.sideOpen } : {}), ...(state.sideClosed ? { closed: state.sideClosed } : {}), ...(state.sidePastOpen ? { past: state.sidePastOpen } : {}) };
}

/** 사이드바에서 고른 서브에이전트 줄의 id. 고른 세션 아래에 지금 그 줄이 보일 때만 있다 */
export function sideAgentOf(state: Pick<DeskState, 'items' | 'selected' | 'sideAgent' | 'sideOpen' | 'sideClosed' | 'sidePastOpen'>): string | undefined {
  const picked = state.sideAgent;
  const item = deskSessions(state.items)[state.selected];
  if (!picked || !item || picked.session !== item.id) return undefined;
  return sideAgents(item, sideFoldOf(state))?.agents.some((agent) => agent.id === picked.agent) ? picked.agent : undefined;
}

/** 지난 세션 묶음을 가르는 데 쓰는 지금 상태 */
function pastViewOf(state: DeskState, now = Date.now()): PastView {
  return { pinned: new Set(state.slots.filter((id, slot): id is string => id !== undefined && slot < state.layout)), kept: new Set([...(state.flagged ?? []), ...(state.unseenDone ?? [])]), now };
}

/** 사이드바에서 고른 줄이 지난 세션 줄이면 그 스페이스 이름. 그 줄이 지금 보일 때만 있다 */
export function sidePastOf(state: DeskState): string | undefined {
  const picked = state.sidePastAt;
  const sessions = deskSessions(state.items);
  const item = sessions[state.selected];
  // 사이드바를 고르는 동안(앞글쇠가 이어지는 동안)에만 있다
  if (!state.prefix || !picked || !item || picked.session !== item.id || picked.space !== item.projectName) return undefined;
  const space = deskSpaces(state.items).find((entry) => entry.name === picked.space)!;
  return sideSpace(sessions, space, state.selected, sideFoldOf(state), pastViewOf(state)).past > 0 ? picked.space : undefined;
}

/** 지난 세션 묶음을 펴거나 접고 그 줄을 고른다. 접을 때 지난 세션을 고르고 있었으면 남는 세션으로 옮긴다 */
export function setSidePast(state: DeskState, space: string, open: boolean): DeskState {
  const sessions = deskSessions(state.items);
  const others = (state.sidePastOpen ?? []).filter((name) => name !== space);
  const view = pastViewOf(state);
  const hides = (index: number) => endedLongAgo(sessions[index]!, view.now, view.kept) && !view.pinned.has(sessions[index]!.id);
  let selected = state.selected;
  if (!open && sessions[selected]?.projectName === space && hides(selected)) {
    const stays = sessions.map((_, index) => index).filter((index) => sessions[index]!.projectName === space && !hides(index));
    selected = stays.at(-1) ?? selected;
  }
  const session = sessions[selected];
  // 앞글쇠를 이어 둔다: 다음 방향키가 칸의 CLI로 가지 않게
  return { ...state, prefix: true, selected, sideAgent: undefined, sidePastOpen: open ? [...others, space] : others, sidePastAt: session ? { space, session: session.id } : undefined, browsing: true, message: BROWSING };
}

/** 사이드바 ↑↓(앞글쇠 다음): 세션 줄, 펴진 서브에이전트 줄, 지난 세션 줄을 차례로 지난다 */
function sideMove(state: DeskState, by: -1 | 1): DeskState {
  const sessions = deskSessions(state.items);
  const targets = sideTargets(state.items, state.selected, sideFoldOf(state), pastViewOf(state));
  const agent = sideAgentOf(state);
  const past = sidePastOf(state);
  const at = Math.max(0, targets.findIndex((target) => target.index === state.selected && target.agent === agent && target.past === past));
  const to = targets[Math.max(0, Math.min(targets.length - 1, at + by))];
  const base: DeskState = { ...state, browsing: true, message: BROWSING };
  if (!to) return { ...base, selected: 0, sideAgent: undefined, sidePastAt: undefined };
  const session = sessions[to.index];
  return { ...base, selected: to.index, sideAgent: to.agent && session ? { session: session.id, agent: to.agent } : undefined, sidePastAt: to.past !== undefined && session ? { space: to.past, session: session.id } : undefined };
}

/** 사이드바 →(앞글쇠 다음): 세션의 서브에이전트를 모두 펴고, 이미 폈으면 첫 줄로 들어간다. ←: 서브에이전트 줄이면 세션 줄로, 세션 줄이면 접는다 */
function sideFold(state: DeskState, right: boolean): DeskState {
  const item = deskSessions(state.items)[state.selected];
  const base: DeskState = { ...state, browsing: true, message: BROWSING };
  if (!item) return base;
  const line = sidePastOf(state);
  if (line !== undefined) return setSidePast(state, line, right);
  const fold = sideFoldOf(state);
  const open = state.sideOpen ?? [];
  const closed = state.sideClosed ?? [];
  const without = (list: readonly string[]) => list.filter((id) => id !== item.id);
  const shown = sideAgents(item, fold);
  if (!right) {
    if (sideAgentOf(state)) return { ...base, sideAgent: undefined };
    // 접을 서브에이전트가 없는 지난 세션 줄의 ←는 편 지난 세션 묶음을 접는다
    if (!shown) return state.sidePastOpen?.includes(item.projectName) && endedLongAgo(item, Date.now(), pastViewOf(state).kept) ? setSidePast(state, item.projectName, false) : base;
    return { ...base, sideOpen: without(open), sideClosed: [...without(closed), item.id] };
  }
  if (sideAgentOf(state)) return base;
  if ((item.agents ?? []).every((agent) => agent.kind !== 'subagent')) return { ...base, message: '이 세션에는 서브에이전트가 없습니다' };
  if (!open.includes(item.id) || !shown) return { ...base, sideOpen: [...without(open), item.id], sideClosed: without(closed) };
  const first = shown.agents[0];
  return first ? { ...base, sideAgent: { session: item.id, agent: first.id } } : base;
}

/**
 * 활동 기록을 칸 하나에 고정한다(#1411). 빈 칸에 놓고, 빈 칸이 없으면 칸 수를 늘려 놓는다. 이미 고정했으면 그 칸을 알린다.
 * 터미널이 든 칸은 덮어쓰지 않는다(빈 칸이 없으면 이유를 알리고 그만둔다). 고른 칸은 그대로다
 */
function pinActivity(start: DeskState, session: string, agent: string, effects: Effect[]): DeskState {
  const id = pinId(session, agent);
  const inside = start.inside;
  const say = (text: string): Partial<DeskState> => (inside ? { inside: { ...inside, note: text } } : { message: text });
  const existing = start.slots.findIndex((slot, at) => slot === id && at < start.layout);
  if (existing >= 0) return { ...start, ...say(`이미 ${existing + 1}번 칸에 고정되어 있습니다`) };
  if (allPanes(start).some(({ tab, panes }) => tab.id !== start.tab && panes.slots.includes(id))) return { ...start, ...say('이미 다른 탭의 칸에 고정되어 있습니다') };
  let layout = start.layout;
  let grid = start.grid;
  const empty = (): number => start.slots.findIndex((slot, at) => slot === undefined && at < layout);
  let target = empty();
  // 직접 나눈 배치는 바로 고르는 배치로 덮지 않는다
  if (target < 0 && layout < 4 && presetOf(gridFor(layout, grid)) !== undefined) {
    layout = layout < 2 ? 2 : 4;
    grid = PRESET_GRIDS[layout === 2 ? 2 : 4];
    target = empty();
  }
  if (target < 0) return { ...start, ...say('빈 칸이 없습니다. Ctrl-b x로 칸을 비운 뒤 다시 고정합니다') };
  const slots = [...start.slots];
  slots[target] = id;
  effects.push({ type: 'layout' });
  const data = inside?.id === session ? inside.data : undefined;
  // 고정한 칸이 보이게 칸 화면으로 돌아가 둔다(에이전트 안 화면은 Esc로 닫는다)
  return { ...start, layout, grid, slots, zoom: false, view: undefined, usageBack: undefined, pins: { ...start.pins, [id]: openPin(session, agent, data) }, ...say(`활동 기록을 ${target + 1}번 칸에 고정했습니다. Esc로 닫으면 칸 화면입니다`) };
}

/** 세션 하나로 간다(#922): 칸 화면으로 돌아와 그 세션을 고르고, 이미 칸에 있으면 그 칸을, 아니면 고른 칸에 연다 */
function jumpTo(start: DeskState, id: string, effects: Effect[]): DeskState {
  const index = deskSessions(start.items).findIndex((item) => item.id === id);
  const state: DeskState = { ...start, view: undefined, usageBack: undefined, switcher: undefined, tree: undefined, inside: undefined, ...(index >= 0 ? { selected: index } : {}) };
  // 고른 칸에 무엇이 있고 보이는 빈 칸이 있으면 빈 칸에 연다(#945: 보던 세션을 바꿔 끼우지 않는다). 크게 보는 중이면 고른 칸을 쓴다
  return openInTab(state, id, 'empty', effects);
}

/** 세션을 여는 길(tabs.openSession)을 지나고 그 결과를 desk의 할 일로 낸다 */
function openInTab(state: DeskState, id: string, how: 'focus' | 'empty', effects: Effect[]): DeskState {
  const opened = openSession(state, id, { how });
  if (opened.result === 'shell-taken') return { ...state, message: SHELL_TAKEN };
  if (opened.result === 'full') return { ...state, message: '이 스페이스에는 세션을 놓을 칸이 없습니다. 탭을 닫거나 셸을 끝낸 뒤 다시 엽니다' };
  const next = opened.state;
  if (opened.result === 'already') {
    if (next.tab !== state.tab || (how === 'empty' && state.zoom && next.focus !== state.focus)) effects.push({ type: 'layout' });
    effects.push({ type: 'reopen', id });
  } else effects.push({ type: 'open', slot: next.focus, id });
  return next;
}

/** 카드 화면을 닫는다: 고른 세션의 스페이스로 간다(ADR-375) */
function leaveCards(state: DeskState, effects: Effect[]): DeskState {
  const closed: DeskState = { ...state, view: undefined };
  const item = deskSessions(state.items)[state.selected];
  if (!item) return closed;
  const next = showSpace(closed, item.projectName);
  if (next.tab !== closed.tab) effects.push({ type: 'layout' });
  return next;
}

/**
 * w로 카드 화면을 열 때 고른 세션이 다른 스페이스의 것이고 사이드바를 고르는 중이 아니면, 지금 스페이스의 고른 칸 세션(없으면 첫 세션)으로 맞춘다.
 * 그래서 열었다 닫기만 하면 보던 탭으로 돌아온다
 */
function openCards(state: DeskState, browsing: boolean): DeskState {
  const space = currentTab(state).space;
  const sessions = deskSessions(state.items);
  if (browsing || space === '' || sessions[state.selected]?.projectName === space) return state;
  const focused = sessions.findIndex((item) => item.id === state.slots[state.focus] && item.projectName === space);
  const at = focused >= 0 ? focused : sessions.findIndex((item) => item.projectName === space);
  return at >= 0 ? { ...state, selected: at } : state;
}

/** 에이전트 안(#1411)을 연다. agent가 있으면 그 서브에이전트의 활동 기록(깊이 2)으로 바로 들어간다. 나무 목록은 닫는다 */
function openInsideAt(state: DeskState, id: string, agent: string | undefined, effects: Effect[]): DeskState {
  const item = deskSessions(state.items).find((entry) => entry.id === id);
  if (!item) return { ...state, tree: undefined, message: '에이전트 안을 볼 세션이 없습니다' };
  // 덮는 화면은 하나만 둔다
  if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
  if (state.fleets) effects.push({ type: 'fleets', effect: { type: 'close' } });
  if (state.runtime) effects.push({ type: 'runtime', effect: { type: 'close' } });
  effects.push({ type: 'inside-open', id });
  return { ...state, tree: undefined, switcher: undefined, prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, fleets: undefined, runtime: undefined, folder: undefined, changes: undefined, inside: openInside(id, item.title, agent ? { depth: 2, agent } : {}) };
}

/** 스페이스 화면의 키(#887): 앞글쇠 없이 카드를 고르고 연다. 칸으로 보낼 글자는 없다 */
function spaceKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const sessions = deskSessions(state.items);
  const base: DeskState = state.message ? { ...state, message: undefined } : state;
  const move = (by: number) => ({ ...base, selected: Math.max(0, Math.min(sessions.length - 1, state.selected + by)) });
  if (key === UP || key === UP_APP || key === LEFT || key === LEFT_APP || key === 'k' || key === 'h') return move(-1);
  if (key === DOWN || key === DOWN_APP || key === RIGHT || key === RIGHT_APP || key === 'j' || key === 'l') return move(1);
  if (key === '\t' || key === '\x1b[Z') {
    // 다음(Shift-Tab이면 앞) 스페이스의 첫 세션
    const spaces = deskSpaces(state.items);
    if (spaces.length === 0) return base;
    const at = Math.max(0, spaces.findIndex((space) => space.sessions.includes(state.selected)));
    const next = spaces[(at + (key === '\t' ? 1 : spaces.length - 1)) % spaces.length]!;
    return { ...base, selected: next.sessions[0]! };
  }
  if (key === ESC || key === 'w') return leaveCards(base, effects);
  // 에이전트 안(#1411): 고른 세션의 메인·서브에이전트 카드와 코드 조각. Enter(칸에 열기)는 그대로 두고 s로 들어간다
  if (key === 's') {
    const item = sessions[state.selected];
    return item ? openInsideAt(base, item.id, undefined, effects) : base;
  }
  // 확인 필요 줄의 번호(#934): 그 세션을 고른다. 여는 것은 Enter다(CLI에는 아무 키도 보내지 않는다)
  if (/^[1-9]$/.test(key)) {
    const entry = needsYou(state, Date.now())[Number(key) - 1];
    return entry ? { ...base, selected: entry.index } : base;
  }
  if (key === '\r' || key === '\n' || key === 'n' || key === 'p' || key === 'r' || key === ',' || key === '?' || key === 'c' || key === 'g' || key === 'i' || key === 'e' || key === 'f' || key === 'v' || key === 'a' || key === 'd' || key === 'm') return commandKey(base, key, effects);
  return base;
}

/** 사용량 화면을 닫고 연 화면으로 돌아간다 */
function closeUsage(state: DeskState): DeskState {
  return { ...state, view: state.usageBack, usageBack: undefined };
}

/** 사용량 화면의 키(#889): 앞글쇠 없이 계정을 고르고 다시 읽는다. 칸으로 보낼 글자는 없다 */
function usageKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const base: DeskState = state.message ? { ...state, message: undefined } : state;
  const count = state.usage?.accounts.length ?? 0;
  const move = (by: number) => ({ ...base, usageSelected: Math.max(0, Math.min(count - 1, (state.usageSelected ?? 0) + by)) });
  if (key === UP || key === UP_APP || key === LEFT || key === LEFT_APP || key === 'k' || key === 'h') return move(-1);
  if (key === DOWN || key === DOWN_APP || key === RIGHT || key === RIGHT_APP || key === 'j' || key === 'l') return move(1);
  if (key === 'r') {
    effects.push({ type: 'usage', refresh: true });
    return { ...base, message: '사용량을 다시 읽는 중…' };
  }
  if (key === ESC || key === 'q' || key === 'u') return closeUsage(base);
  if (key === 'w') return { ...base, view: 'space', usageBack: undefined };
  if (key === '?') return { ...base, help: true };
  if (key === 'n' || key === 'g' || key === 'f') return commandKey(base, key, effects);
  return base;
}

function confirmKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const confirm = state.confirm!;
  if (key === 'y' || key === 'Y' || key === '\r') {
    if (confirm.action === 'quit') effects.push({ type: 'quit', confirmed: true });
    else if (confirm.action === 'close') {
      const slot = state.slots.indexOf(confirm.id);
      if (slot >= 0) effects.push({ type: 'close', slot, id: confirm.id, confirmed: true });
    }
    else if (confirm.action === 'tab') effects.push({ type: 'tab-close', id: confirm.id, confirmed: true });
    else effects.push({ type: 'session', action: confirm.action, id: confirm.id });
    return { ...state, confirm: undefined, message: undefined };
  }
  return { ...state, confirm: undefined, message: '그만두었습니다' };
}

function renameKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const rename = state.rename!;
  if (key === ESC || key === '\x03') return { ...state, rename: undefined, message: '이름 바꾸기를 그만두었습니다' };
  if (key === '\r') {
    effects.push({ type: 'rename', id: rename.id, label: rename.text.trim() });
    return { ...state, rename: undefined };
  }
  if (key === '\x7f' || key === '\b') return { ...state, rename: { ...rename, text: [...rename.text].slice(0, -1).join('') } };
  if (key.startsWith(ESC)) return state;
  const char = key === '\n' ? ' ' : key;
  if (char.codePointAt(0)! < 32) return state;
  return { ...state, rename: { ...rename, text: rename.text + char } };
}

function tabNameKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const input = state.tabName!;
  if (key === ESC || key === '\x03') return { ...state, tabName: undefined, message: '탭 이름 바꾸기를 그만두었습니다' };
  if (key === '\r') {
    effects.push({ type: 'layout' });
    return renameTab({ ...state, tabName: undefined }, input.id, input.text);
  }
  if (key === '\x7f' || key === '\b') return { ...state, tabName: { ...input, text: [...input.text].slice(0, -1).join('') } };
  if (key === '\x15') return { ...state, tabName: { ...input, text: '' } };
  if (key.startsWith(ESC)) return state;
  const char = key === '\n' ? ' ' : key;
  if (char.codePointAt(0)! < 32) return state;
  return { ...state, tabName: { ...input, text: noteAppend(input.text, char) } };
}

function copyKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const copy = state.copy!;
  const id = state.slots[state.focus];
  if (!id) return { ...state, copy: undefined };
  const act = (action: CopyAction, text?: string) => effects.push({ type: 'copy', id, action, ...(text === undefined ? {} : { text }) });
  // 안내는 키를 누를 때마다 지운다(찾지 못함 같은 알림이 남아 있지 않게)
  const base: DeskState = state.message ? { ...state, message: undefined } : state;
  if (copy.search !== undefined) {
    if (key === ESC || key === '\x03') return { ...base, copy: {} };
    if (key === '\r' || key === '\n') {
      if (copy.search) act('search', copy.search);
      return { ...base, copy: {} };
    }
    if (key === '\x7f' || key === '\b') return { ...base, copy: { search: [...copy.search].slice(0, -1).join('') } };
    if (key.startsWith(ESC) || key.codePointAt(0)! < 32) return base;
    return { ...base, copy: { search: copy.search + key } };
  }
  if (key === 'q' || key === ESC || key === '\x03') {
    act('exit');
    return { ...base, copy: undefined };
  }
  if (key === 'y' || key === '\r') {
    act('yank');
    return { ...base, copy: undefined };
  }
  const moves: Record<string, CopyAction> = {
    [UP]: 'up',
    [UP_APP]: 'up',
    k: 'up',
    [DOWN]: 'down',
    [DOWN_APP]: 'down',
    j: 'down',
    [PAGE_UP]: 'pageUp',
    b: 'pageUp',
    '\x15': 'pageUp',
    [PAGE_DOWN]: 'pageDown',
    f: 'pageDown',
    '\x04': 'pageDown',
    ' ': 'pageDown',
    g: 'top',
    G: 'bottom',
    v: 'mark',
    n: 'next',
  };
  const action = moves[key];
  if (action) act(action);
  if (key === '/') return { ...base, copy: { search: '' } };
  return base;
}

function promptKey(state: DeskState, key: string, effects: Effect[]): DeskState {
  const prompt = state.prompt!;
  if (prompt.removing) {
    // 한 번 묻는다: y만 빼고 다른 키는 그만둔다
    const project = prompt.projects[prompt.projectIndex];
    if (project && (key === 'y' || key === 'Y')) {
      effects.push({ type: 'project-remove', id: project.id, name: project.name });
      return { ...state, prompt: undefined, message: `‹${project.name}›을 빼는 중…` };
    }
    return { ...state, prompt: { ...prompt, removing: false } };
  }
  if (key === ESC || key === '\x03') return { ...state, prompt: undefined, message: '새 요청을 닫았습니다' };
  // Ctrl-t: 이 요청의 확인 선언 변경 허용(#916, ADR-164)
  if (key === '\x14') return { ...state, prompt: { ...prompt, allowCheckChanges: !prompt.allowCheckChanges } };
  if (prompt.step === 'project') {
    if (key === UP || key === UP_APP) return { ...state, prompt: { ...prompt, projectIndex: Math.max(0, prompt.projectIndex - 1) } };
    // 끝 줄(projects.length)은 "+ 폴더 열기"다(#916)
    if (key === DOWN || key === DOWN_APP) return { ...state, prompt: { ...prompt, projectIndex: Math.min(prompt.projects.length, prompt.projectIndex + 1) } };
    if (key === '\r' && prompt.projectIndex >= prompt.projects.length) return openFolderScreen({ ...state, prompt: undefined }, effects, 'prompt');
    const picked = prompt.projects[prompt.projectIndex];
    if (key === '\r' && picked) return picked.missing ? state : { ...state, prompt: { ...prompt, step: 'request' } };
    // 등록한 폴더만 빼거나 다시 잇는다(예제에는 folder가 없다)
    if (key === 'x' && picked?.folder) return { ...state, prompt: { ...prompt, removing: true } };
    if (key === 'm' && picked?.folder) return openFolderScreen({ ...state, prompt: undefined }, effects, 'prompt', { id: picked.id, name: picked.name });
    return state;
  }
  if (key === UP || key === UP_APP) return { ...state, prompt: { ...prompt, step: 'project' } };
  if (key === '\t') return { ...state, prompt: { ...prompt, choice: (prompt.choice + 1) % Math.max(1, prompt.choices.length) } };
  if (key === '\r') {
    const request = prompt.text.trim();
    const project = prompt.projects[prompt.projectIndex];
    if (!request || !project || prompt.sending) return state;
    effects.push({ type: 'submit', projectId: project.id, request, choice: prompt.choices[prompt.choice] ?? 'rules', ...(prompt.allowCheckChanges ? { allowCheckChanges: true as const } : {}) });
    return { ...state, prompt: { ...prompt, sending: true } };
  }
  if (key === '\x7f' || key === '\b') {
    const text = [...prompt.text].slice(0, -1).join('');
    effects.push({ type: 'preview', text });
    return { ...state, prompt: { ...prompt, text } };
  }
  // Ctrl-u: 쓴 글을 모두 지운다(#967). 폴더 열기 칸과 같은 키다
  if (key === '\x15') {
    effects.push({ type: 'preview', text: '' });
    return { ...state, prompt: { ...prompt, text: '' } };
  }
  if (key.startsWith(ESC)) return state;
  // 붙여 넣은 줄바꿈은 보내기가 아니라 빈칸으로 둔다. 다른 제어 글자는 버린다
  const char = key === '\n' ? ' ' : key;
  if (char.codePointAt(0)! < 32) return state;
  const text = prompt.text + char;
  // 미리보기는 마지막 글자 기준 하나면 된다: 이 묶음에서 앞서 낸 미리보기를 바꾼다
  const last = effects.findIndex((effect) => effect.type === 'preview');
  if (last >= 0) effects.splice(last, 1);
  effects.push({ type: 'preview', text });
  return { ...state, prompt: { ...prompt, text } };
}

/** 폴더 열기 화면을 연다(#916). 덮는 화면은 하나만 둔다. 홈 폴더 목록은 desk가 받아 채운다 */
export function openFolderScreen(state: DeskState, effects: Effect[], from?: 'prompt', relink?: { id: string; name: string }, here?: string): DeskState {
  if (state.plans) effects.push({ type: 'plans', effect: { type: 'close' } });
  if (state.fleets) effects.push({ type: 'fleets', effect: { type: 'close' } });
  if (state.runtime) effects.push({ type: 'runtime', effect: { type: 'close' } });
  const opened = here === undefined ? openFolder(from, relink) : openFolderHere(here);
  for (const effect of opened.effects) effects.push({ type: 'folder', effect });
  return { ...state, folder: opened.state, prompt: undefined, settings: undefined, records: undefined, detail: undefined, requirements: undefined, plans: undefined, fleets: undefined, runtime: undefined, changes: undefined };
}
