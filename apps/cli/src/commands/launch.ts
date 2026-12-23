import { execFile, spawn as spawnProcess } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, closeSync, openSync } from 'node:fs';
import { access, mkdir, readFile, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { ensureExamples, readInstallMarker, type InstallMarker } from '../install-mode';
import { autoNotice } from '../update-runtime';
import { pickCachePath } from '@jangseung/spec/data-dirs';
import { readEnv } from '@jangseung/spec/env';

/** launch가 띄울 수 있는 모드. local은 개인 PC의 Claude Code 로그인(JANGSEUNG_MODE=claude-code)을 쓴다 */
export type LaunchMode = 'local' | 'commandcode' | 'codex';

export const LAUNCH_MODES: readonly LaunchMode[] = ['local', 'commandcode', 'codex'];

/** 모드 → JANGSEUNG_MODE 값. local은 README의 studio:local과 같게 claude-code를 쓴다 */
export const MODE_ENV: Record<LaunchMode, string> = { local: 'claude-code', commandcode: 'commandcode', codex: 'codex' };

/** 이미 떠 있는지 확인할 때 `/api/health` 본문의 `app`에 있어야 하는 b-studio 표지 */
export const STUDIO_MARKER = 'b-studio';

/** 떠 있는지·준비됐는지 보는 경로. 응답 본문의 `app`이 b-studio 표지다. 스튜디오에는 화면이 없다(ADR-186) */
export const HEALTH_PATH = '/api/health';

const READY_TIMEOUT_MS = 90_000;
const READY_INTERVAL_MS = 1_000;
const LOG_TAIL_LINES = 20;

/**
 * 중첩 라우트가 살아 있는지 확인하는 경로(`app/api/health/routes/route.ts`). 오래 켜둔 dev 서버가
 * 병합을 여러 번 겪으면 최상위 라우트(`/`, `/api/health`)는 응답해도 이 라우트는 스테일한 라우트 표 때문에
 * HTML 404를 돌려주는 경우가 있었다 — 그 차이로 "이미 떠 있는 서버"가 재시작이 필요한지를 가른다.
 */
const NESTED_HEALTH_PATH = '/api/health/routes';
/** 스테일한 서버를 죽인 뒤 포트가 풀릴 때까지 기다리는 한도·간격 */
const EXIT_WAIT_TIMEOUT_MS = 5_000;
const EXIT_WAIT_INTERVAL_MS = 200;

export interface ProbeResult {
  /** 응답을 받았는지(상태 코드와 무관) */
  reachable: boolean;
  /** HTTP 상태 코드(응답을 못 받았으면 0) */
  status: number;
  body: string;
}

/** 묶음에서 실행 중일 때(설치본 모드)만 있는 정보. 표지가 없으면(저장소 체크아웃) deps에 없다 */
export interface InstalledApp {
  marker: InstallMarker;
  /** 서버를 돌릴 Node 실행 파일(절대 경로). 묶음의 node다 */
  nodeBinary: string;
  /** 사용자 쓰기 가능한 예제 폴더. 설치 폴더에는 쓰지 않는다 */
  examplesDest: string;
}

/**
 * 데이터 폴더의 서버 잠금 상태(ADR-308). 서버가 되는 앞단이 커널 잠금(flock)을 쥐고, 죽으면 커널이 푼다.
 * `unknown`은 "없음"이 아니라 "모름"이다(파일 시스템 오류 등)
 */
export type LockState = { state: 'free' } | { state: 'held'; pid?: number } | { state: 'unknown'; reason: string };

export interface ExecResult {
  code: number;
  stdout: string;
  stderr: string;
}

/**
 * `jangseung launch`가 쓰는 바깥 세계. 테스트는 이걸 바꿔 끼워 colima를 켜거나 스튜디오를 실제로 띄우지 않는다.
 */
export interface LaunchDeps {
  platform: NodeJS.Platform;
  env: NodeJS.ProcessEnv;
  /** 저장소 루트. 여기서 스튜디오 서버를 띄운다 */
  repoRoot: string;
  /** 로그·PID 파일 경로 */
  paths: { log: string; pid: string; /** 서버 잠금 파일(앞단이 쥔다. 지우지 않는다) */ lock: string; /** 앞단이 Node와 잇는 소켓을 두는 폴더(권한 0700은 앞단이 만들고 확인한다) */ run: string };
  /** http 확인 */
  probe: (url: string) => Promise<ProbeResult>;
  /** 준비 확인 사이의 지연 */
  sleep: (ms: number) => Promise<void>;
  /** 명령을 실행하고 출력을 모은다 (docker info·colima) */
  exec: (command: string, args: readonly string[]) => Promise<ExecResult>;
  /** 분리된 자식 프로세스를 띄운다(부모가 끝나도 살아 있게). stdout·stderr는 logPath로 보낸다 */
  spawn: (command: string, args: readonly string[], options: { cwd: string; env: NodeJS.ProcessEnv; logPath: string }) => { pid: number | undefined };
  /** 앞단 실행 파일로 잠금이 비었는지 본다(잠깐 잡았다 놓는다). 서버가 되는 것은 launch가 아니라 앞단이다 */
  probeLock: (frontBinary: string, lockFile: string) => Promise<LockState>;
  /** pid가 살아 있는지(스테일한 서버를 죽이기 전에 확인한다) */
  isAlive: (pid: number) => boolean;
  /** 분리해 띄운 프로세스 그룹에 신호를 보낸다(`jangseung stop`과 같은 방식) */
  killGroup: (pid: number, signal: NodeJS.Signals) => void;
  /**
   * 지금 pnpm-lock.yaml의 해시. 읽을 수 없으면(예: 테스트의 가짜 repoRoot) undefined를 돌려주고,
   * 그러면 의존성 확인 단계를 건너뛴다 — 실제 저장소에는 항상 pnpm-lock.yaml이 있다
   */
  lockfileHash: () => Promise<string | undefined>;
  /** 파일이 있는지(앞단 실행 파일 확인) */
  fileExists: (file: string) => Promise<boolean>;
  /** 마지막으로 `pnpm install`을 성공시킨 시점의 lockfileHash. 적힌 적 없으면 undefined */
  readInstallMarker: () => Promise<string | undefined>;
  /** `pnpm install`이 성공한 뒤 지금 해시를 적어 둔다(다음 launch가 다시 설치하지 않게) */
  writeInstallMarker: (hash: string) => Promise<void>;
  /** 설치본 모드(묶음에서 실행)이면 있다. 있으면 pnpm install·cargo build를 하지 않고 서버를 묶음의 node로 띄운다 */
  installed?: InstalledApp;
  /** 설치본의 예제를 `dest`에 준비한다(없는 것만 복사). 설치본 모드에서만 부른다 */
  prepareExamples?: (dest: string) => Promise<void>;
  readyTimeoutMs?: number;
  readyIntervalMs?: number;
  /** 새 판 알림 한 줄(하루 한 번 확인, 끄면 없음). 없으면 알리지 않는다. 던지지 않는다 */
  updateNotice?: () => Promise<string | undefined>;
  /**
   * 사람에게 예/아니오를 묻는다(#943). 터미널이 아니면(파이프·CI·에이전트) 없다 — 그때는 묻지 않고 바깥 상태를 바꾸는 일(colima start)을 하지 않는다
   */
  ask?: (question: string) => Promise<boolean>;
}

export interface LaunchOptions {
  mode: LaunchMode;
  port: number;
  /** 새로 띄울 때 서버 환경에 채울 값. 사용자가 이미 정한 변수는 덮어쓰지 않는다 */
  serverEnv?: Record<string, string>;
  /** 새로 띄운 서버를 기다리는 동안 확인할 때마다 지난 시간(ms)을 알린다(진행 표시용) */
  onWaiting?: (elapsedMs: number) => void;
}

/** 요청에 쓰는 주소(경로 포함) */
export function studioUrl(port: number): string {
  return `${studioOrigin(port)}/`;
}

/** 스튜디오 주소(끝 슬래시 없음). 터미널 작업대가 붙는 곳이다 */
export function studioOrigin(port: number): string {
  return `http://127.0.0.1:${port}`;
}

/** `/api/health` 본문에 b-studio 표지(`app`)가 있는지 */
export function isBStudioHealth(body: string): boolean {
  try {
    const parsed = JSON.parse(body) as { app?: unknown } | null;
    return parsed?.app === STUDIO_MARKER;
  } catch {
    return false;
  }
}

/** 앞단(Rust, crates/jangseung-server)의 릴리스 실행 파일. `cargo build --release -p jangseung-server`가 만든다 */
export function frontBinaryPath(repoRoot: string): string {
  return path.join(repoRoot, 'target', 'release', 'jangseung-server');
}

/** 앞단을 빌드하는 cargo 인자. 작업 폴더에 기대지 않도록 Cargo.toml 경로를 준다. 바뀐 것이 없으면 cargo가 바로 끝난다 */
export function frontBuildArgs(repoRoot: string): string[] {
  return ['build', '--release', '--locked', '--manifest-path', path.join(repoRoot, 'Cargo.toml'), '-p', 'jangseung-server'];
}

/** 개발 모드(저장소 체크아웃)의 서버 명령. 저장소 루트에서 부르고 `pnpm exec`가 node_modules/.bin을 PATH에 넣는다는 전제다 */
const DEV_SERVER_COMMAND: readonly string[] = ['pnpm', 'exec', 'tsx', '--tsconfig', 'apps/studio/tsconfig.json', 'apps/studio/server/main.ts'];

/** 설치본 모드의 서버 명령. pnpm 없이 묶음의 node가 tsx를 돌리고, 모든 경로가 절대 경로라 작업 폴더에 기대지 않는다 */
export function installedServerCommand(repoRoot: string, nodeBinary: string): string[] {
  return [nodeBinary, path.join(repoRoot, 'node_modules', 'tsx', 'dist', 'cli.mjs'), '--tsconfig', path.join(repoRoot, 'apps', 'studio', 'tsconfig.json'), path.join(repoRoot, 'apps', 'studio', 'server', 'main.ts')];
}

/**
 * `jangseung launch`가 앞단 실행 파일에 넘기는 인자(개발 모드는 저장소 루트에서 부른다). 순수 함수라 테스트로 확인한다.
 * 공개 포트는 앞단이 열고, `--` 뒤의 명령(Next 없이 도는 API 서버 apps/studio/server, tsx로 바로 돈다)을 앞단이 유닉스 소켓의 자식으로 띄운다.
 * 화면이 없어 next dev 길은 두지 않는다(ADR-186, ADR-188, ADR-195)
 */
export function launchArgs(port: number, runDir: string, lockFile: string, serverCommand: readonly string[] = DEV_SERVER_COMMAND): string[] {
  return ['--hostname', '127.0.0.1', '--port', String(port), '--run-dir', runDir, '--lock-file', lockFile, '--', ...serverCommand];
}

/**
 * 스튜디오를 화면 없이 뒤에서 띄운다. 이미 떠 있으면 재사용하고, Docker가 꺼져 있으면 물어서 colima를 켠다(묻지 못하면 켜는 법만 알린다).
 * 브라우저는 열지 않는다(화면은 터미널 작업대뿐, ADR-186). 실패하면 로그 끝을 보여 주고 종료 코드 1.
 */
export async function runLaunch(options: LaunchOptions, deps: LaunchDeps): Promise<number> {
  const url = studioUrl(options.port);
  const origin = studioOrigin(options.port);
  const envMode = MODE_ENV[options.mode];
  const info = (text: string) => console.log(text);

  const frontBinary = frontBinaryPath(deps.repoRoot);
  // 서버를 죽인 뒤 다시 띄우는 길이면 true. 이때 잠금이 아직 쥐어져 있으면 옛 서버가 안 끝난 것이다
  let restarting = false;

  // 1. 이미 떠 있나 — 새로 띄우지 않고 재사용한다. 단, 중첩 라우트 표가 스테일하면(아래) 재시작한다.
  // 헬스의 표지로 알아본다(화면이 없으니 첫 화면은 보지 않는다)
  const existing = await deps.probe(`${origin}${HEALTH_PATH}`);
  if (existing.reachable) {
    if (!isBStudioHealth(existing.body)) {
      console.error(`포트 ${options.port}에 다른 프로그램이 응답합니다. --port로 다른 포트를 지정하세요.`);
      return 1;
    }
    const stored = await readPidFile(deps.paths.pid, envMode);
    // 오래 켜둔 dev 서버는 병합을 여러 번 겪으면 최상위 라우트는 응답해도 중첩 라우트 표가 스테일해질 수 있다.
    // 그러면 여기서 재사용하지 않고 죽인 뒤 2·3단계로 내려가 새로 띄운다
    const nested = await deps.probe(`${origin}${NESTED_HEALTH_PATH}`);
    const stale = !nested.reachable || nested.status !== 200;
    if (!stale) {
      info(`이미 스튜디오가 ${url}에서 실행 중입니다 (모드 ${stored.mode}).`);
      finish(info);
      await announceUpdate(deps, info);
      return 0;
    }
    info(`스튜디오가 떠 있지만 라우트 표가 오래된 것 같아 다시 켭니다 (포트 ${options.port}).`);
    restarting = true;
    if (stored.pid !== null && deps.isAlive(stored.pid)) {
      try {
        deps.killGroup(stored.pid, 'SIGTERM');
      } catch (error) {
        console.error(`스테일한 서버(PID ${stored.pid})를 멈추지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
        return 1;
      }
      await waitForExit(deps, stored.pid);
    }
    // 여기서 return하지 않고 2·3단계(Docker 확인 → 새로 띄우기)로 이어진다
  }

  // 1b. health가 답하지 않아도 서버가 기동 중일 수 있다 — 잠금이 쥐어져 있으면 두 번째 서버를 띄우지 않고 그 서버를 기다린다(ADR-308).
  // 앞단 실행 파일이 아직 없으면(처음) 잠금을 볼 수 없다. 모름은 여기서 알리지 않고, 빌드 뒤 3c에서 다시 보고 알린다
  if (await deps.fileExists(frontBinary)) {
    const early = await deps.probeLock(frontBinary, deps.paths.lock);
    if (early.state === 'held') return attachToRunning(options, deps, early.pid, restarting, info);
  }

  // 2. Docker — 이미 켜져 있으면 건드리지 않는다
  const docker = await deps.exec('docker', ['info']);
  if (docker.code !== 0) {
    const colima = await deps.exec('colima', ['version']);
    if (colima.code !== 0) {
      console.error('Docker를 켤 수 없습니다. Docker Desktop이나 colima를 켜세요(colima가 있으면 `colima start`).');
      return 1;
    }
    // colima start는 VM을 켜거나(처음이면) 새로 만든다. 다른 프로젝트와 함께 쓰는 VM이라 묻고 켠다(#943).
    // 물을 수 없으면(터미널이 아님) 켜지 않고 켜는 법만 알린다 — HOME이 다른 환경에서 새 VM을 만들려 한 적이 있다
    const agreed = deps.ask ? await deps.ask('Docker가 꺼져 있습니다. colima를 켤까요? (colima start)') : false;
    if (!agreed) {
      console.error('Docker가 꺼져 있습니다. `colima start`(또는 Docker Desktop)로 켠 뒤 다시 실행하세요.');
      return 1;
    }
    info('colima를 시작합니다… (colima start)');
    const started = await deps.exec('colima', ['start']);
    if (started.stdout.trim()) info(started.stdout.trimEnd());
    if (started.stderr.trim()) console.error(started.stderr.trimEnd());
    if (started.code !== 0) {
      console.error('colima start가 실패했습니다. 위 출력을 확인하세요.');
      return 1;
    }
  }

  // 설치본 모드(묶음에서 실행)에는 저장소·pnpm·cargo가 없다. 묶음이 이미 의존성과 앞단 실행 파일을 담고 있어 3·3b를 건너뛴다
  const installed = deps.installed;
  if (!installed) {
    // 3. 의존성 — pnpm-lock.yaml이 마지막으로 설치를 끝냈을 때와 달라졌으면 먼저 설치한다.
    // git pull로 새 의존성이 들어와도 아무도 pnpm install을 불러 주지 않아서, 안 그러면 Next.js가
    // "Module not found" 오류 화면을 띄운 채로 서버가 뜬다
    const lockHash = await deps.lockfileHash();
    if (lockHash !== undefined && lockHash !== (await deps.readInstallMarker())) {
      info('pnpm-lock.yaml이 바뀌어 의존성을 설치합니다… (pnpm install)');
      const install = await deps.exec('pnpm', ['install', '--frozen-lockfile', '--prefer-offline']);
      if (install.stdout.trim()) info(install.stdout.trimEnd());
      if (install.stderr.trim()) console.error(install.stderr.trimEnd());
      if (install.code !== 0) {
        console.error('pnpm install이 실패했습니다. 깨진 서버를 띄우지 않고 멈춥니다. 위 출력을 확인하세요.');
        return 1;
      }
      await deps.writeInstallMarker(lockHash);
    }

    // 3b. 앞단(Rust) — 공개 포트를 여는 실행 파일이다(ADR-195). 바뀐 것이 없으면 cargo가 바로 끝난다.
    // 빌드하지 못하면 옛 방식(Node가 공개 포트를 직접 여는 것)으로 돌아가지 않고 멈춘다 — 앞단 없이 뜬 서버는 인증 판단의 앞단이 없는 다른 서버다
    info('앞단(Rust 서버)을 확인합니다… (cargo build --release -p jangseung-server)');
    const build = await deps.exec('cargo', frontBuildArgs(deps.repoRoot));
    if (build.code !== 0) {
      if (build.stdout.trim()) info(build.stdout.trimEnd());
      if (build.stderr.trim()) console.error(build.stderr.trimEnd());
      console.error('앞단(Rust 서버)을 빌드하지 못했습니다. 서버를 띄우지 않고 멈춥니다. Rust 툴체인(cargo, https://rustup.rs)을 확인하세요.');
      return 1;
    }
  }
  if (!(await deps.fileExists(frontBinary))) {
    console.error(
      installed
        ? `앞단 실행 파일이 없습니다: ${frontBinary}. 설치한 묶음이 깨진 것 같습니다. 다시 설치하세요. 서버를 띄우지 않고 멈춥니다.`
        : `앞단 실행 파일이 없습니다: ${frontBinary}. \`cargo build --release -p jangseung-server\`가 만드는 파일입니다. 서버를 띄우지 않고 멈춥니다.`,
    );
    return 1;
  }

  // 3c. 서버 잠금 — 쥔 쪽이 있으면 띄우지 않는다. 판정하지 못하면 health 판정(위에서 답이 없었다)으로 계속하되 알린다
  const lock = await deps.probeLock(frontBinary, deps.paths.lock);
  if (lock.state === 'held') return attachToRunning(options, deps, lock.pid, restarting, info);
  if (lock.state === 'unknown') {
    console.error(`서버 잠금을 판정하지 못해 health 판정만으로 띄웁니다(서버가 둘 뜰 수 있습니다): ${lock.reason}`);
  }

  // 4. 띄우기 — 부모가 끝나도 살아 있게 분리하고, 로그·PID를 남긴다
  await mkdir(path.dirname(deps.paths.pid), { recursive: true });
  const env: NodeJS.ProcessEnv = { ...withDefaults(deps.env, options.serverEnv), JANGSEUNG_MODE: envMode };
  if (installed && !readEnv(env, 'JANGSEUNG_PROJECTS_DIR')?.trim()) {
    // 기본 예제 폴더(`<cwd>/../../examples`)는 설치 폴더 안이다. 예제에서 세션을 열면 그 폴더에 git init이 일어나므로 사용자 데이터 폴더로 옮겨 쓴다.
    // 사용자가 폴더를 정했으면(JANGSEUNG_PROJECTS_DIR) 그대로 쓰고 복사하지 않는다
    try {
      await (deps.prepareExamples ?? ((dest: string) => ensureExamples(path.join(deps.repoRoot, 'examples'), dest)))(installed.examplesDest);
    } catch (error) {
      console.error(`예제 폴더를 준비하지 못했습니다: ${error instanceof Error ? error.message : String(error)}. 서버를 띄우지 않고 멈춥니다.`);
      return 1;
    }
    env.JANGSEUNG_PROJECTS_DIR = installed.examplesDest;
  }
  const serverCommand = installed ? installedServerCommand(deps.repoRoot, installed.nodeBinary) : undefined;
  const child = deps.spawn(frontBinary, launchArgs(options.port, deps.paths.run, deps.paths.lock, serverCommand), { cwd: deps.repoRoot, env, logPath: deps.paths.log });
  await writeFile(deps.paths.pid, `${JSON.stringify({ pid: child.pid, port: options.port, mode: options.mode }, null, 2)}\n`, { mode: 0o600 });
  info(`스튜디오를 시작합니다 (모드 ${options.mode}, 포트 ${options.port}, 로그 ${deps.paths.log})`);

  // 5. 준비 확인 — 최대 90초, 1초 간격
  const timeoutMs = deps.readyTimeoutMs ?? READY_TIMEOUT_MS;
  const intervalMs = deps.readyIntervalMs ?? READY_INTERVAL_MS;
  // 띄운 앞단이 준비 전에 끝나고 잠금도 비었으면(다른 launch가 이긴 것도 아님) 끝까지 기다리지 않는다(#1974)
  const spawnedPid = child.pid;
  const gaveUp =
    spawnedPid === undefined
      ? undefined
      : async (): Promise<boolean> => {
          if (deps.isAlive(spawnedPid)) return false;
          return (await deps.probeLock(frontBinary, deps.paths.lock)).state === 'free';
        };
  const ready = await waitForReady(deps, `${origin}${HEALTH_PATH}`, timeoutMs, intervalMs, options.onWaiting, gaveUp);
  if (ready === 'exited') {
    console.error(`스튜디오 앞단(PID ${spawnedPid})이 준비되기 전에 끝났습니다. 로그 끝 ${LOG_TAIL_LINES}줄:`);
    for (const line of await tailLog(deps.paths.log, LOG_TAIL_LINES)) console.error(`  ${line}`);
    console.error(`전체 로그: ${deps.paths.log}`);
    return 1;
  }
  if (ready !== 'ready') {
    console.error(`스튜디오가 ${Math.round(timeoutMs / 1_000)}초 안에 응답하지 않았습니다. 로그 끝 ${LOG_TAIL_LINES}줄:`);
    for (const line of await tailLog(deps.paths.log, LOG_TAIL_LINES)) console.error(`  ${line}`);
    console.error(`전체 로그: ${deps.paths.log}`);
    return 1;
  }

  // 5b. 같은 때에 다른 launch도 띄웠으면 잠금을 얻은 쪽은 하나다(진 앞단은 Node를 띄우지 않고 끝난다).
  // 이긴 쪽의 pid로 PID 파일을 바로잡는다(안 그러면 `jangseung stop`이 이미 끝난 pid를 찾는다)
  if (lock.state === 'free') {
    const holder = await deps.probeLock(frontBinary, deps.paths.lock);
    if (holder.state === 'held' && holder.pid !== undefined && holder.pid !== child.pid) {
      await writeFile(deps.paths.pid, `${JSON.stringify({ pid: holder.pid, port: options.port, mode: options.mode }, null, 2)}\n`, { mode: 0o600 });
      info(`같은 때에 다른 launch가 서버(PID ${holder.pid})를 먼저 띄워 그 서버를 씁니다.`);
    }
  }

  // 6. 안내
  info(`스튜디오가 떴습니다: ${url}`);
  info(`종료: jangseung stop · 로그: ${deps.paths.log}`);
  finish(info);
  await announceUpdate(deps, info);
  return 0;
}

/** 새 판이 있으면 한 줄로 알린다. 스튜디오는 이미 떠 있어서 기다려도 띄우기를 막지 않는다(확인에는 상한이 있다) */
async function announceUpdate(deps: LaunchDeps, info: (text: string) => void): Promise<void> {
  const line = await deps.updateNotice?.().catch(() => undefined);
  if (line) info(line);
}

/**
 * 잠금을 쥔 서버가 있다 → 두 번째 서버를 띄우지 않고 그 서버가 health에 답할 때까지 기다린다(기동 중일 수 있다).
 * 다시 켜는 길(라우트 표가 스테일해 죽였다)에서 아직 쥐고 있으면 옛 서버가 안 끝난 것이라 멈춘다
 */
async function attachToRunning(options: LaunchOptions, deps: LaunchDeps, holderPid: number | undefined, restarting: boolean, info: (text: string) => void): Promise<number> {
  const who = holderPid === undefined ? '' : ` (PID ${holderPid})`;
  if (restarting) {
    console.error(`옛 서버${who}가 아직 끝나지 않아(잠금을 쥐고 있습니다) 새로 띄우지 않고 멈춥니다. 잠시 뒤 다시 실행하세요.`);
    return 1;
  }
  const origin = studioOrigin(options.port);
  info(`이미 다른 launch가 띄운 서버${who}가 있습니다. 새로 띄우지 않고 준비를 기다립니다.`);
  const timeoutMs = deps.readyTimeoutMs ?? READY_TIMEOUT_MS;
  const intervalMs = deps.readyIntervalMs ?? READY_INTERVAL_MS;
  const ready = await waitForReady(deps, `${origin}${HEALTH_PATH}`, timeoutMs, intervalMs, options.onWaiting);
  if (ready !== 'ready') {
    console.error(`서버${who}가 ${Math.round(timeoutMs / 1_000)}초 안에 응답하지 않았습니다. 새로 띄우지 않았습니다. 로그: ${deps.paths.log}`);
    return 1;
  }
  info(`이미 스튜디오가 ${studioUrl(options.port)}에서 실행 중입니다.`);
  finish(info);
  await announceUpdate(deps, info);
  return 0;
}

/** 다음에 할 일을 알린다. 토큰은 찍지 않는다(터미널 기록에 남는다) */
function finish(info: (text: string) => void): void {
  info('터미널 작업대: jangseung desk');
}

/** base에 없는(또는 빈) 변수만 defaults로 채운다 */
function withDefaults(base: NodeJS.ProcessEnv, defaults: Record<string, string> | undefined): NodeJS.ProcessEnv {
  const env = { ...base };
  for (const [key, value] of Object.entries(defaults ?? {})) {
    // 새 이름과 옛 이름을 모두 본다: 사용자가 옛 이름으로 정한 값 위에 새 이름의 기본값이 덮이지 않게 한다
    if (!readEnv(env, key)?.trim()) env[key] = value;
  }
  return env;
}

/** PID 파일에서 pid와 CLI 모드를 읽는다. 없거나 깨졌으면 pid=null, mode=요청한 모드의 JANGSEUNG_MODE 값 */
async function readPidFile(file: string, fallbackMode: string): Promise<{ pid: number | null; mode: string }> {
  const raw = await readFile(file, 'utf8').catch(() => undefined);
  if (raw === undefined) return { pid: null, mode: fallbackMode };
  try {
    const parsed = JSON.parse(raw) as { pid?: unknown; mode?: unknown };
    const pid = typeof parsed.pid === 'number' ? parsed.pid : null;
    const mode = typeof parsed.mode === 'string' ? (MODE_ENV[parsed.mode as LaunchMode] ?? parsed.mode) : fallbackMode;
    return { pid, mode };
  } catch {
    return { pid: null, mode: fallbackMode };
  }
}

/**
 * 헬스가 200을 돌려줄 때까지 기다린다. 응답이 와도 200이 아니면(아직 컴파일 중인 오류 화면 등) 더 기다린다.
 * `gaveUp`이 참이면(띄운 앞단이 끝났고 기다릴 서버도 없음) 상한 전에 'exited'로 끝낸다
 */
async function waitForReady(
  deps: LaunchDeps,
  url: string,
  timeoutMs: number,
  intervalMs: number,
  onWaiting?: (elapsedMs: number) => void,
  gaveUp?: () => Promise<boolean>,
): Promise<'ready' | 'timeout' | 'exited'> {
  for (let waited = 0; waited <= timeoutMs; waited += intervalMs) {
    if (waited > 0) await deps.sleep(intervalMs);
    onWaiting?.(waited);
    const result = await deps.probe(url);
    if (result.reachable && result.status === 200) return 'ready';
    if (gaveUp && (await gaveUp())) return 'exited';
  }
  return 'timeout';
}

/** 스테일한 서버에 SIGTERM을 보낸 뒤 포트가 풀릴 때까지(프로세스가 죽을 때까지) 잠깐 기다린다 */
async function waitForExit(deps: LaunchDeps, pid: number): Promise<void> {
  for (let waited = 0; waited < EXIT_WAIT_TIMEOUT_MS && deps.isAlive(pid); waited += EXIT_WAIT_INTERVAL_MS) {
    await deps.sleep(EXIT_WAIT_INTERVAL_MS);
  }
}

async function tailLog(file: string, lines: number): Promise<string[]> {
  const text = await readFile(file, 'utf8').catch(() => '');
  return text.split('\n').filter((line) => line.length > 0).slice(-lines);
}

/**
 * 앞단 실행 파일의 `--probe-lock`으로 본다: 종료 코드 0=비었다, 10=쥔 쪽이 있다(`held <pid>`), 그 밖은 모름.
 * 모름을 "비었다"로 바꾸지 않는다. 실행 자체가 안 되는 경우(옛 실행 파일이 이 인자를 모름 포함)도 모름이다
 */
async function realProbeLock(frontBinary: string, lockFile: string, cwd: string): Promise<LockState> {
  try {
    await mkdir(path.dirname(lockFile), { recursive: true });
  } catch (error) {
    return { state: 'unknown', reason: `잠금 파일 폴더를 만들지 못했습니다: ${error instanceof Error ? error.message : String(error)}` };
  }
  const result = await realExec(frontBinary, ['--probe-lock', '--lock-file', lockFile], cwd);
  if (result.code === 0) return { state: 'free' };
  if (result.code === 10) {
    const pid = Number(/^held (\d+)$/m.exec(result.stdout)?.[1]);
    return Number.isInteger(pid) && pid > 0 ? { state: 'held', pid } : { state: 'held' };
  }
  return { state: 'unknown', reason: result.stderr.trim() || `종료 코드 ${result.code}` };
}

async function realProbe(url: string): Promise<ProbeResult> {
  try {
    const response = await fetch(url, { redirect: 'manual', signal: AbortSignal.timeout(5_000) });
    return { reachable: true, status: response.status, body: await response.text().catch(() => '') };
  } catch {
    return { reachable: false, status: 0, body: '' };
  }
}

/**
 * 외부 명령(docker·colima·pnpm install·cargo)을 저장소 루트에서 돌린다. 작업 폴더를 정하지 않으면 사용자가 `b-studio`를 친 폴더에서 돌아
 * `pnpm install`이 남의 프로젝트에 설치될 수 있다(#1448). `pnpm studio`는 pnpm이 저장소 루트에서 돌려서 드러나지 않았다
 */
function realExec(command: string, args: readonly string[], cwd: string): Promise<ExecResult> {
  return new Promise((resolve) => {
    execFile(command, [...args], { cwd, maxBuffer: 8 * 1024 * 1024 }, (error, stdout, stderr) => {
      const code = error ? (typeof (error as { code?: unknown }).code === 'number' ? (error as { code: number }).code : 1) : 0;
      resolve({ code, stdout: stdout ?? '', stderr: stderr ?? '' });
    });
  });
}

/**
 * launch가 남기는 로그 파일을 연다. 없으면 0600으로 만들고, 이미 있으면 권한을 0600으로 조인다 —
 * 개발 서버가 요청 주소를 쿼리까지 찍으므로, 그 로그는 이 사용자만 읽을 수 있어야 한다
 * (같은 컴퓨터의 다른 사용자 계정도 읽을 수 있으면 토큰이 막으려던 상대에게 그대로 열린다)
 */
export function openLaunchLog(file: string): number {
  const fd = openSync(file, 'a', 0o600);
  try {
    chmodSync(file, 0o600);
  } catch {
    // 권한을 조이지 못해도 로그를 남기는 것은 막지 않는다
  }
  return fd;
}

function realSpawn(command: string, args: readonly string[], { cwd, env, logPath }: { cwd: string; env: NodeJS.ProcessEnv; logPath: string }): { pid: number | undefined } {
  // 로그 파일을 열어 자식의 stdout·stderr로 넘긴다. 부모는 곧 끝나므로 연 fd는 바로 닫는다(자식은 복사본을 갖는다)
  const log = openLaunchLog(logPath);
  try {
    const child = spawnProcess(command, [...args], { cwd, env, detached: true, stdio: ['ignore', log, log] });
    child.unref();
    return { pid: child.pid };
  } finally {
    closeSync(log);
  }
}

/** 저장소 루트의 pnpm-lock.yaml 해시. 파일이 없으면(가짜 repoRoot 등) undefined */
async function realLockfileHash(repoRoot: string): Promise<string | undefined> {
  try {
    const content = await readFile(path.join(repoRoot, 'pnpm-lock.yaml'));
    return createHash('sha256').update(content).digest('hex');
  } catch {
    return undefined;
  }
}

/** 마지막 설치 표지 파일. 없으면(한 번도 설치한 적 없음) undefined */
async function realReadInstallMarker(file: string): Promise<string | undefined> {
  const raw = await readFile(file, 'utf8').catch(() => undefined);
  const trimmed = raw?.trim();
  return trimmed || undefined;
}

async function realWriteInstallMarker(file: string, hash: string): Promise<void> {
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, `${hash}\n`, { mode: 0o600 });
}

/** 실제 환경에서 도는 launch deps */
export function createLaunchDeps(env: NodeJS.ProcessEnv = process.env, platform: NodeJS.Platform = process.platform): LaunchDeps {
  const launchDir = pickCachePath(env.HOME ?? homedir(), 'launch');
  const repoRoot = path.resolve(import.meta.dirname, '../../../..');
  const installMarker = path.join(launchDir, 'install.hash');
  const marker = readInstallMarker(repoRoot);
  return {
    platform,
    env,
    repoRoot,
    paths: { log: path.join(launchDir, 'studio.log'), pid: path.join(launchDir, 'studio.pid'), lock: path.join(launchDir, 'studio.lock'), run: path.join(launchDir, 'run') },
    probe: realProbe,
    probeLock: (frontBinary, lockFile) => realProbeLock(frontBinary, lockFile, repoRoot),
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    exec: (command, args) => realExec(command, args, repoRoot),
    spawn: realSpawn,
    fileExists: (file) => access(file).then(() => true, () => false),
    lockfileHash: () => realLockfileHash(repoRoot),
    readInstallMarker: () => realReadInstallMarker(installMarker),
    writeInstallMarker: (hash) => realWriteInstallMarker(installMarker, hash),
    // `jangseung stop`과 같은 방식: 살아 있는지는 신호 0으로, 죽이기는 프로세스 그룹(-pid)으로
    isAlive: (pid) => {
      try {
        process.kill(pid, 0);
        return true;
      } catch {
        return false;
      }
    },
    killGroup: (pid, signal) => {
      process.kill(-pid, signal);
    },
    // 설치본 모드: 표지가 있을 때만. 예제는 `~/.cache/jangseung/examples`(새 자리가 없고 옛 `~/.cache/b-studio/examples`가 있으면 그것)로 옮겨 쓴다(데이터 폴더는 launch와 같은 HOME 기준)
    ...(marker ? { installed: { marker, nodeBinary: process.execPath, examplesDest: pickCachePath(env.HOME ?? homedir(), 'examples') } } : {}),
    updateNotice: () => autoNotice(env),
    // 입력과 출력이 모두 터미널일 때만 묻는다(#943)
    ...(process.stdin.isTTY && process.stderr.isTTY ? { ask: askYesNo } : {}),
  };
}

/** 터미널에서 예/아니오를 묻는다. 빈 답은 예다 */
async function askYesNo(question: string): Promise<boolean> {
  const { createInterface } = await import('node:readline/promises');
  const prompt = createInterface({ input: process.stdin, output: process.stderr });
  try {
    const answer = (await prompt.question(`${question} [Y/n] `)).trim().toLowerCase();
    return answer === '' || answer === 'y' || answer === 'yes' || answer === '예' || answer === 'ㅛ';
  } finally {
    prompt.close();
  }
}

/** CLI 진입점. 실제 deps로 runLaunch를 부른다 */
export function launch(options: LaunchOptions): Promise<number> {
  return runLaunch(options, createLaunchDeps());
}
