import { execFileSync, spawn } from 'node:child_process';
import { accessSync, constants, lstatSync, readFileSync, realpathSync, statSync } from 'node:fs';
import path from 'node:path';
import { readInstallMarker } from '../install-mode';
import type { UpdateResult } from '../update-check';
import { APP_ROOT, realCheckDeps } from '../update-runtime';
import { checkUpdate } from '../update-check';
import { createStopDeps, isFrontCommand, runStop } from './stop';

/** `jangseung update --check`의 종료 코드. 0 최신 · 10 새 판 있음 · 11 확인 못 함(그 밖의 오류는 1·2) */
export const CHECK_EXIT = { current: 0, newer: 10, unknown: 11 } as const;

/**
 * 올릴 수 있는 tap(#1964). 저장소와 tap을 bot-loop 조직으로 옮긴 뒤 새로 설치하면 `bot-loop/jangseung`,
 * 그 전에 설치했으면 로컬 tap 이름이 `dj258255/jangseung`으로 남는다(clone 주소는 GitHub가 넘겨 준다).
 * tap까지 적은 완전한 이름으로 올려야 공식 저장소나 다른 tap에 같은 이름의 cask가 생겨도 다른 것을 올리지 않고,
 * Homebrew 6+의 tap 신뢰도 설치 때 남은 이름과 맞는다
 */
export const KNOWN_TAPS: readonly string[] = ['bot-loop/jangseung', 'dj258255/jangseung'];

/** 설치본을 올리는 명령(인자 배열로 넘긴다) */
export function brewUpgradeArgs(tap: string): readonly string[] {
  return ['upgrade', '--cask', `${tap}/jangseung`];
}

/** 설치 기록은 수 KB다. 이보다 크면 읽지 않는다(크기는 읽기 전에 본다) */
const MAX_RECEIPT_BYTES = 1024 * 1024;

/**
 * 설치본이 어느 tap에서 왔는지 Homebrew 설치 기록에서 읽는다(#1964). 기록은 `<Caskroom>/jangseung/.metadata/INSTALL_RECEIPT.json`이고
 * 앱 폴더는 `<Caskroom>/jangseung/<판>/jangseung/app`이다. 그 모양이 아니거나, 기록이 없거나·링크이거나·너무 크거나·깨졌으면 undefined.
 * 받을 수 있는 값인지는 부르는 쪽이 `KNOWN_TAPS`로 본다
 */
/** 설치본의 앱 폴더(`<Caskroom>/jangseung/<판>/jangseung/app`)에서 `<Caskroom>/jangseung`. 그 꼴이 아니면 undefined */
function caskDirOf(appRoot: string): string | undefined {
  const caskDir = path.resolve(appRoot, '../../..');
  if (path.basename(caskDir) !== 'jangseung' || path.basename(path.dirname(caskDir)) !== 'Caskroom') return undefined;
  return caskDir;
}

/** 설치본이 차지하는 폴더: Homebrew면 모든 판을 담은 `<Caskroom>/jangseung`, 아니면 앱 폴더 */
export function installRootOf(appRoot: string): string {
  return caskDirOf(appRoot) ?? path.resolve(appRoot);
}

export function readInstalledTap(appRoot: string): string | undefined {
  const caskDir = caskDirOf(appRoot);
  if (caskDir === undefined) return undefined;
  const file = path.join(caskDir, '.metadata', 'INSTALL_RECEIPT.json');
  try {
    const stat = lstatSync(file);
    if (!stat.isFile() || stat.size > MAX_RECEIPT_BYTES) return undefined;
    const parsed = JSON.parse(readFileSync(file, 'utf8')) as { source?: { tap?: unknown } } | null;
    const tap = parsed?.source?.tap;
    return typeof tap === 'string' ? tap : undefined;
  } catch {
    return undefined;
  }
}

/**
 * launch의 PID 파일이 가리키는 스튜디오. 저장소 체크아웃에서 띄운 개발용 스튜디오도 같은 PID 파일을 쓴다(#1972).
 * - none: 떠 있지 않음
 * - install: 이 설치본의 것이거나 확인하지 못함(올리기 전에 멈춰야 함)
 * - elsewhere: 설치 폴더 밖의 앞단 실행 파일임을 확인함(올려도 그 스튜디오의 파일은 바뀌지 않음)
 */
export type StudioState = { kind: 'none' } | { kind: 'install' } | { kind: 'elsewhere'; executable: string };

export interface StudioProbe {
  /** PID 파일의 pid. 파일이 없거나 읽지 못하면 undefined */
  pid: number | undefined;
  alive: (pid: number) => boolean;
  /** `ps -o command=`. 읽지 못하면 undefined */
  command: (pid: number) => string | undefined;
  /** 링크를 푼 실제 경로. 구하지 못하면 undefined */
  realpath: (p: string) => string | undefined;
}

/** 경로를 비교할 꼴: macOS 기본 볼륨은 대소문자와 유니코드 정규화를 구분하지 않으므로 둘 다 접는다(접을수록 "안"이 넓어져 멈추는 쪽) */
function foldPath(p: string): string {
  return p.normalize('NFC').toLowerCase();
}

/**
 * 떠 있는 스튜디오가 이 설치본의 것인지 가린다. "설치 폴더 밖"은 확실할 때만이다: 명령줄이 앞단 실행 파일이고, 그 경로가 절대 경로이며,
 * 실행 파일과 설치 폴더의 실제 경로를 모두 구했고, 실행 파일이 설치 폴더 안이 아닐 때. 그 밖은 모두 install(지금처럼 멈추고 올림)
 */
export function classifyStudio(installRoot: string | undefined, probe: StudioProbe): StudioState {
  const { pid } = probe;
  if (pid === undefined || !probe.alive(pid)) return { kind: 'none' };
  const INSTALL: StudioState = { kind: 'install' };
  if (installRoot === undefined) return INSTALL;
  const command = probe.command(pid)?.trim();
  if (!command || !isFrontCommand(command)) return INSTALL;
  const executable = command.split(/\s+/)[0];
  if (executable === undefined || !path.isAbsolute(executable)) return INSTALL;
  const realExe = probe.realpath(executable);
  const realRoot = probe.realpath(installRoot);
  if (realExe === undefined || realRoot === undefined) return INSTALL;
  const exe = foldPath(realExe);
  const root = foldPath(realRoot);
  if (exe === root || exe.startsWith(root.endsWith(path.sep) ? root : root + path.sep)) return INSTALL;
  return { kind: 'elsewhere', executable };
}

export interface UpdateDeps {
  /** 묶음에서 실행 중인지(표지가 있는지) */
  installed: boolean;
  /** 새 판 확인. 사람이 부른 명령이라 기록을 건너뛰고 늘 네트워크로 묻는다 */
  check: () => Promise<UpdateResult>;
  /** PATH에서 brew를 찾는다. 없으면 undefined */
  findBrew: () => string | undefined;
  /** 설치본이 온 tap(Homebrew 설치 기록). 모르면 undefined */
  installedTap: () => string | undefined;
  /** launch가 띄운 스튜디오가 떠 있는지, 이 설치본의 것인지 */
  studio: () => StudioState;
  /** `jangseung stop`과 같은 로직. 종료 코드를 돌려준다 */
  stopStudio: () => Promise<number>;
  /** brew를 실행한다(출력은 그대로 이어 보인다). 종료 코드 */
  runBrew: (brew: string, args: readonly string[]) => Promise<number>;
  /** 터미널이 아니면 없다 */
  ask?: (question: string) => Promise<boolean>;
  out: (line: string) => void;
  err: (line: string) => void;
}

export interface UpdateOptions {
  check: boolean;
  yes: boolean;
  json: boolean;
}

function describe(result: UpdateResult): string {
  if (result.status === 'newer') return `새 판 ${result.latest}이 있습니다(지금 ${result.current}). 받으려면 jangseung update`;
  if (result.status === 'current') return `최신입니다(${result.current})`;
  return `새 판을 확인하지 못했습니다: ${result.reason}`;
}

export async function runUpdate(options: UpdateOptions, deps: UpdateDeps): Promise<number> {
  if (options.check) {
    const result = await deps.check();
    if (options.json) deps.out(JSON.stringify(result.status === 'unknown' ? { status: result.status, current: result.current ?? null, reason: result.reason } : { status: result.status, current: result.current, latest: result.latest }));
    else deps.out(describe(result));
    return CHECK_EXIT[result.status];
  }

  if (!deps.installed) {
    deps.err('저장소에서 실행 중이라 jangseung update는 아무것도 바꾸지 않습니다(brew로 설치한 경우에만 올립니다).');
    deps.err('저장소를 받아 쓰는 경우: git pull 뒤 pnpm install. 새 판이 있는지는 jangseung update --check로 봅니다.');
    return 2;
  }

  const result = await deps.check();
  if (result.status === 'current') {
    deps.out(describe(result));
    return 0;
  }
  // 확인하지 못했으면 brew가 알아서 판단하게 둔다(탭이 GitHub보다 늦거나 빠를 수 있다)
  deps.out(describe(result));

  const brew = deps.findBrew();
  if (!brew) {
    deps.err('PATH에서 brew를 찾지 못했습니다. Homebrew를 설치했는지, 이 터미널의 PATH에 brew가 있는지 확인하세요.');
    deps.err(`직접 올리려면: brew upgrade --cask ${KNOWN_TAPS[0]}/jangseung`);
    return 1;
  }

  // 어느 tap에서 왔는지 모르면 올리지 않는다: 다른 tap의 같은 이름 cask를 올리거나 tap을 새로 받지 않게. 스튜디오도 멈추기 전에 본다
  const tap = deps.installedTap();
  if (tap === undefined || !KNOWN_TAPS.includes(tap)) {
    deps.err(tap === undefined ? 'Homebrew 설치 기록에서 이 설치본이 온 tap을 찾지 못해 올리지 않았습니다.' : `이 설치본은 모르는 tap(${tap})에서 왔다고 기록돼 있어 올리지 않았습니다.`);
    deps.err('brew tap으로 받은 tap을 확인한 뒤 맞는 쪽으로 직접 올리세요:');
    for (const known of KNOWN_TAPS) deps.err(`  brew upgrade --cask ${known}/jangseung`);
    return 1;
  }
  const args = brewUpgradeArgs(tap);

  const studio = deps.studio();
  if (studio.kind === 'elsewhere') {
    deps.out(`떠 있는 스튜디오는 이 설치본이 아니라 ${studio.executable}에서 띄운 것이라 멈추지 않고 올립니다.`);
  }
  if (studio.kind === 'install') {
    deps.err('스튜디오가 떠 있습니다. 올리는 동안 설치 폴더의 옛 판이 지워지므로 먼저 멈춰야 합니다(진행 중인 세션의 CLI도 함께 끝납니다. 열려 있는 desk가 있으면 닫으세요).');
    if (!options.yes) {
      if (!deps.ask) {
        deps.err('묻지 못하는 환경이라 멈추지 않았습니다. jangseung stop 뒤 다시 실행하거나 --yes로 멈추고 올리세요.');
        return 1;
      }
      if (!(await deps.ask('스튜디오를 멈추고 올릴까요?'))) {
        deps.err('취소했습니다. 바꾼 것이 없습니다.');
        return 1;
      }
    }
    const stopped = await deps.stopStudio();
    if (stopped !== 0) {
      deps.err('스튜디오를 멈추지 못해 올리지 않았습니다.');
      return 1;
    }
  }

  deps.out(`${brew} ${args.join(' ')}`);
  const code = await deps.runBrew(brew, args);
  if (code !== 0) {
    deps.err(`brew가 종료 코드 ${code}로 끝났습니다. 위 출력을 확인하세요.`);
    return 1;
  }
  deps.out('올렸습니다. 다음에 jangseung을 실행하면 새 판입니다.');
  return 0;
}

/** PATH의 폴더에서 실행할 수 있는 `brew`를 찾는다(상대 경로 항목은 건너뛴다) */
export function findInPath(name: string, envPath: string | undefined): string | undefined {
  for (const dir of (envPath ?? '').split(path.delimiter)) {
    if (!dir || !path.isAbsolute(dir)) continue;
    const file = path.join(dir, name);
    try {
      if (!statSync(file).isFile()) continue;
      accessSync(file, constants.X_OK);
      return file;
    } catch {
      // 다음 폴더
    }
  }
  return undefined;
}

function readPid(file: string): number | undefined {
  try {
    const pid = (JSON.parse(readFileSync(file, 'utf8')) as { pid?: unknown } | null)?.pid;
    return typeof pid === 'number' ? pid : undefined;
  } catch {
    return undefined;
  }
}

function realStudioProbe(pidFile: string): StudioProbe {
  return {
    pid: readPid(pidFile),
    alive: (pid) => {
      try {
        process.kill(pid, 0);
        return true;
      } catch {
        return false;
      }
    },
    command: (pid) => {
      try {
        return execFileSync('ps', ['-o', 'command=', '-p', String(pid)], { encoding: 'utf8', maxBuffer: 1024 * 1024, timeout: 5_000 });
      } catch {
        return undefined;
      }
    },
    realpath: (p) => {
      try {
        return realpathSync.native(p);
      } catch {
        return undefined;
      }
    },
  };
}

async function askYesNo(question: string): Promise<boolean> {
  const { createInterface } = await import('node:readline/promises');
  const prompt = createInterface({ input: process.stdin, output: process.stderr });
  try {
    const answer = (await prompt.question(`${question} [y/N] `)).trim().toLowerCase();
    return answer === 'y' || answer === 'yes' || answer === '예' || answer === 'ㅛ';
  } finally {
    prompt.close();
  }
}

export function createUpdateDeps(env: NodeJS.ProcessEnv = process.env): UpdateDeps {
  const stopDeps = createStopDeps(env);
  const check = realCheckDeps(env);
  return {
    installed: readInstallMarker(APP_ROOT) !== undefined,
    check: () => checkUpdate(check, { force: true }),
    findBrew: () => findInPath('brew', env.PATH),
    installedTap: () => readInstalledTap(APP_ROOT),
    studio: () => classifyStudio(installRootOf(APP_ROOT), realStudioProbe(stopDeps.paths.pid)),
    stopStudio: () => runStop(stopDeps),
    runBrew: (brew, args) =>
      new Promise((resolve) => {
        const child = spawn(brew, [...args], { stdio: 'inherit', env });
        child.on('error', () => resolve(127));
        child.on('close', (code) => resolve(code ?? 1));
      }),
    ...(process.stdin.isTTY && process.stderr.isTTY ? { ask: askYesNo } : {}),
    out: (line) => console.log(line),
    err: (line) => console.error(line),
  };
}

export function update(options: UpdateOptions): Promise<number> {
  return runUpdate(options, createUpdateDeps());
}
