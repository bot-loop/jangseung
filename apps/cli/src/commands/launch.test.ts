import { closeSync } from 'node:fs';
import { chmod, mkdtemp, readFile, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { frontBinaryPath, frontBuildArgs, HEALTH_PATH, installedServerCommand, isBStudioHealth, LAUNCH_MODES, launchArgs, MODE_ENV, openLaunchLog, runLaunch, studioOrigin, studioUrl, type ExecResult, type LaunchDeps, type LockState, type ProbeResult } from './launch';

let dir: string;

beforeEach(async () => {
  dir = await mkdtemp(path.join(tmpdir(), 'launch-'));
});

afterEach(() => {
  vi.restoreAllMocks();
});

interface Harness {
  deps: LaunchDeps;
  probes: string[];
  execs: Array<{ command: string; args: string[] }>;
  spawns: Array<{ command: string; args: string[]; cwd: string; env: NodeJS.ProcessEnv; logPath: string }>;
  killed: Array<{ pid: number; signal: NodeJS.Signals }>;
  markerWrites: string[];
  examplesPrepared: string[];
  lockProbes: string[];
}

function harness(
  options: {
    probe?: ProbeResult[];
    exec?: ExecResult[];
    platform?: NodeJS.Platform;
    alivePids?: number[];
    /** 지금 pnpm-lock.yaml 해시. 생략하면 undefined(실제 저장소가 아닌 테스트에서는 의존성 확인을 건너뛴다) */
    lockHash?: string;
    /** 마지막 설치 표지에 적혀 있던 해시 */
    installMarker?: string;
    /** 사람에게 묻는 답(#943). 생략하면 묻지 못하는 환경(터미널이 아님)이다 */
    answer?: boolean;
    /** 앞단 실행 파일이 빌드 뒤에도 없는 상태 */
    frontMissing?: boolean;
    /** 설치본 모드(묶음에서 실행). 표지가 있는 상태다 */
    installed?: boolean;
    /** 설치본의 예제 복사가 하는 일. 생략하면 부른 목적지만 기록한다 */
    prepareExamples?: (dest: string) => Promise<void>;
    /** 사용자 환경에 미리 있는 값 */
    env?: NodeJS.ProcessEnv;
    /** 잠금 확인이 차례로 돌려줄 상태. 다 쓰면 비었다(free) */
    lock?: LockState[];
    /** 띄운 앞단(4242)이 준비 전에 끝난 상태. 생략하면 띄운 뒤 살아 있다 */
    childExits?: boolean;
  } = {},
): Harness {
  const probes: string[] = [];
  const execs: Harness['execs'] = [];
  const spawns: Harness['spawns'] = [];
  const killed: Array<{ pid: number; signal: NodeJS.Signals }> = [];
  const markerWrites: string[] = [];
  const examplesPrepared: string[] = [];
  const lockProbes: string[] = [];
  const lockQueue = [...(options.lock ?? [])];
  const alive = new Set(options.alivePids ?? []);
  const probeQueue = [...(options.probe ?? [])];
  const execQueue = [...(options.exec ?? [])];
  const deps: LaunchDeps = {
    platform: options.platform ?? 'darwin',
    env: { PATH: '/usr/bin:/bin', HOME: dir, JANGSEUNG_BACKENDS: 'kept', ...options.env },
    repoRoot: '/repo',
    paths: { log: path.join(dir, 'studio.log'), pid: path.join(dir, 'studio.pid'), lock: path.join(dir, 'studio.lock'), run: path.join(dir, 'run') },
    probeLock: async (binary, file) => {
      lockProbes.push(`${binary} ${file}`);
      return lockQueue.shift() ?? { state: 'free' };
    },
    probe: async (url) => {
      probes.push(url);
      return probeQueue.shift() ?? { reachable: false, status: 0, body: '' };
    },
    sleep: async () => {},
    exec: async (command, args) => {
      execs.push({ command, args: [...args] });
      return execQueue.shift() ?? { code: 0, stdout: '', stderr: '' };
    },
    spawn: (command, args, spawnOptions) => {
      spawns.push({ command, args: [...args], ...spawnOptions });
      if (options.childExits !== true) alive.add(4242);
      return { pid: 4242 };
    },
    isAlive: (pid) => alive.has(pid),
    killGroup: (pid, signal) => {
      alive.delete(pid);
      killed.push({ pid, signal });
    },
    lockfileHash: async () => options.lockHash,
    readInstallMarker: async () => options.installMarker,
    writeInstallMarker: async (hash) => {
      markerWrites.push(hash);
    },
    fileExists: async () => options.frontMissing !== true,
    readyTimeoutMs: 3,
    readyIntervalMs: 1,
    ...(options.answer === undefined ? {} : { ask: async () => options.answer! }),
    ...(options.installed
      ? {
          installed: { marker: { version: '0.1.0', arch: 'arm64', node: '22.12.0' }, nodeBinary: '/app/node/bin/node', examplesDest: path.join(dir, 'data', 'examples') },
          prepareExamples: async (dest: string) => {
            examplesPrepared.push(dest);
            await options.prepareExamples?.(dest);
          },
        }
      : {}),
  };
  return { deps, probes, execs, spawns, killed, markerWrites, examplesPrepared, lockProbes };
}

/** 앞단 빌드 명령(cargo는 바뀐 것이 없으면 바로 끝난다) */
const CARGO_BUILD = 'cargo build --release --locked --manifest-path /repo/Cargo.toml -p jangseung-server';
const OK: ExecResult = { code: 0, stdout: '', stderr: '' };
const FAIL: ExecResult = { code: 1, stdout: '', stderr: 'fail' };
const up: ProbeResult = { reachable: true, status: 200, body: '<title>b-studio</title>' };
/** 새 서버의 /api/health: b-studio 표지를 싣는다 */
const health: ProbeResult = { reachable: true, status: 200, body: '{"status":"ok","app":"b-studio","terminal":true}' };
/** 옛 서버의 /api/health: 표지가 없다 */
const oldHealth: ProbeResult = { reachable: true, status: 200, body: '{"status":"ok"}' };
const upOther: ProbeResult = { reachable: true, status: 200, body: '<title>something else</title>' };
/** 최상위 라우트는 응답하지만(reachable) 중첩 라우트 표가 스테일해 404를 돌려주는 상태 */
const stale: ProbeResult = { reachable: true, status: 404, body: '<!doctype html>Not Found' };
const nestedOk: ProbeResult = { reachable: true, status: 200, body: '{"ok":true}' };
const down: ProbeResult = { reachable: false, status: 0, body: '' };

describe('새 판 알림', () => {
  it('새로 띄운 뒤 안내 끝에 한 줄을 더한다', async () => {
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});
    const h = harness({ probe: [down, health] });
    const deps = { ...h.deps, updateNotice: async () => '새 판 0.2.0이 나왔습니다(지금 0.1.0). 받으려면 jangseung update' };
    expect(await runLaunch({ mode: 'local', port: 3000 }, deps)).toBe(0);
    const lines = log.mock.calls.map((call) => String(call[0]));
    expect(lines.at(-1)).toBe('새 판 0.2.0이 나왔습니다(지금 0.1.0). 받으려면 jangseung update');
    expect(lines.filter((line) => line.includes('새 판'))).toHaveLength(1);
  });

  it('이미 떠 있는 서버를 재사용할 때도 알린다', async () => {
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});
    const h = harness({ probe: [health, nestedOk] });
    const deps = { ...h.deps, updateNotice: async () => '새 판 알림' };
    expect(await runLaunch({ mode: 'local', port: 3000 }, deps)).toBe(0);
    expect(log.mock.calls.map((call) => String(call[0])).at(-1)).toBe('새 판 알림');
  });

  it('잠금을 쥔 서버(기동 중)를 기다려 붙을 때도 알린다', async () => {
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});
    const h = harness({ probe: [down, down, health], lock: [{ state: 'held', pid: 777 }] });
    expect(await runLaunch({ mode: 'local', port: 3000 }, { ...h.deps, updateNotice: async () => '새 판 알림' })).toBe(0);
    expect(log.mock.calls.map((call) => String(call[0])).at(-1)).toBe('새 판 알림');
  });

  it('알림이 없거나 확인이 던져도 launch는 그대로 성공한다', async () => {
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});
    const quiet = harness({ probe: [health, nestedOk] });
    expect(await runLaunch({ mode: 'local', port: 3000 }, { ...quiet.deps, updateNotice: async () => undefined })).toBe(0);
    const broken = harness({ probe: [health, nestedOk] });
    expect(await runLaunch({ mode: 'local', port: 3000 }, { ...broken.deps, updateNotice: async () => { throw new Error('boom'); } })).toBe(0);
    expect(log.mock.calls.map((call) => String(call[0])).join('\n')).not.toContain('새 판');
  });

  it('서버를 띄우지 못하면 알리지 않는다', async () => {
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});
    let called = false;
    const h = harness({ probe: [upOther] });
    expect(await runLaunch({ mode: 'local', port: 3000 }, { ...h.deps, updateNotice: async () => ((called = true), 'x') })).toBe(1);
    expect(called).toBe(false);
  });
});

describe('launch 유틸', () => {
  it('모드와 인자를 만든다', () => {
    expect(LAUNCH_MODES).toEqual(['local', 'commandcode', 'codex']);
    expect(MODE_ENV).toEqual({ local: 'claude-code', commandcode: 'commandcode', codex: 'codex' });
    // 쓸 수 없게 된 데모 모드는 알 수 없는 모드다(main.ts가 이 목록으로 --mode를 거절한다)
    expect(LAUNCH_MODES).not.toContain('demo');
    expect(studioUrl(3123)).toBe('http://127.0.0.1:3123/');
    expect(studioOrigin(3123)).toBe('http://127.0.0.1:3123');
    // 공개 포트는 Rust 앞단이 열고, Node 서버(tsx, Next 없음)는 앞단이 소켓의 자식으로 띄운다(ADR-195)
    expect(launchArgs(3000, '/run', '/run/../studio.lock')).toEqual(['--hostname', '127.0.0.1', '--port', '3000', '--run-dir', '/run', '--lock-file', '/run/../studio.lock', '--', 'pnpm', 'exec', 'tsx', '--tsconfig', 'apps/studio/tsconfig.json', 'apps/studio/server/main.ts']);
    expect(frontBinaryPath('/repo')).toBe('/repo/target/release/jangseung-server');
    expect(frontBuildArgs('/repo')).toEqual(['build', '--release', '--locked', '--manifest-path', '/repo/Cargo.toml', '-p', 'jangseung-server']);
    expect(HEALTH_PATH).toBe('/api/health');
    expect(isBStudioHealth('{"status":"ok","app":"b-studio"}')).toBe(true);
    expect(isBStudioHealth('{"status":"ok"}')).toBe(false);
    expect(isBStudioHealth('<title>b-studio</title>')).toBe(false);
    expect(isBStudioHealth('')).toBe(false);
  });

  it('로그 파일은 이 사용자만 읽게(0600) 만들고, 이미 있으면 열 때 권한을 조인다', async () => {
    // 이미 넓은 권한으로 만들어진 파일(옛 방식)
    const existing = path.join(dir, 'studio.log');
    await writeFile(existing, '이전 내용\n');
    await chmod(existing, 0o644);
    closeSync(openLaunchLog(existing));
    expect((await stat(existing)).mode & 0o777).toBe(0o600);

    // 새로 만드는 파일
    const fresh = path.join(dir, 'fresh.log');
    closeSync(openLaunchLog(fresh));
    expect((await stat(fresh)).mode & 0o777).toBe(0o600);
  });
});

describe('runLaunch', () => {
  it('이미 스튜디오가 떠 있으면 새로 띄우지 않고 재사용한다', async () => {
    const h = harness({ probe: [health, nestedOk] });
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.spawns).toEqual([]);
    expect(log.mock.calls.flat().join('\n')).toContain('이미 스튜디오가');
  });

  it('다른 프로그램이 그 포트에 있으면 다른 포트를 안내하고 종료 코드 1', async () => {
    const h = harness({ probe: [upOther, upOther] });
    vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
  });

  it('Docker가 꺼져 있고 colima도 없으면 켜지 않고 종료 코드 1', async () => {
    const h = harness({ probe: [down], exec: [FAIL, FAIL] });
    vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.execs.map((entry) => entry.command)).toEqual(['docker', 'colima']); // colima start는 부르지 않는다
    expect(h.spawns).toEqual([]);
  });

  it('Docker가 꺼져 있고 colima가 있어도 묻지 못하는 환경이면 colima를 켜지 않고 켜는 법을 알린다(#943)', async () => {
    const h = harness({ probe: [down], exec: [FAIL, OK] });
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.execs.map((entry) => `${entry.command} ${entry.args.join(' ')}`)).toEqual(['docker info', 'colima version']);
    expect(errors.mock.calls.flat().join('\n')).toContain('colima start');
    expect(h.spawns).toEqual([]);
  });

  it('Docker가 꺼져 있고 colima를 켤지 물어 아니라고 하면 켜지 않는다(#943)', async () => {
    const h = harness({ probe: [down], exec: [FAIL, OK], answer: false });
    vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.execs.map((entry) => entry.args.join(' '))).not.toContain('start');
    expect(h.spawns).toEqual([]);
  });

  it('Docker가 꺼져 있고 colima가 있으면 물어서 그러라고 할 때 colima start 후 띄우고, 모드·환경 변수를 넘긴다', async () => {
    const h = harness({ probe: [down, health], exec: [FAIL, OK, { code: 0, stdout: 'colima started', stderr: '' }], answer: true });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3123 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => `${entry.command} ${entry.args.join(' ')}`)).toEqual(['docker info', 'colima version', 'colima start', CARGO_BUILD]);
    expect(h.spawns).toHaveLength(1);
    const spawn = h.spawns[0]!;
    expect(spawn.command).toBe('/repo/target/release/jangseung-server');
    expect(spawn.args).toEqual(launchArgs(3123, path.join(dir, 'run'), path.join(dir, 'studio.lock')));
    expect(spawn.cwd).toBe('/repo');
    expect(spawn.logPath).toBe(path.join(dir, 'studio.log'));
    // 모드는 JANGSEUNG_MODE로, 사용자 환경 변수는 그대로 넘긴다
    expect(spawn.env.JANGSEUNG_MODE).toBe('claude-code');
    expect(spawn.env.JANGSEUNG_BACKENDS).toBe('kept');
    // PID 파일에 pid·포트·모드를 남긴다
    expect(JSON.parse(await readFile(path.join(dir, 'studio.pid'), 'utf8'))).toEqual({ pid: 4242, port: 3123, mode: 'local' });
  });

  it('Docker가 켜져 있으면 colima를 건드리지 않는다', async () => {
    const h = harness({ probe: [down, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'commandcode', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => entry.command)).toEqual(['docker', 'cargo']);
    expect(h.spawns[0]!.env.JANGSEUNG_MODE).toBe('commandcode');
  });

  it('준비되지 않으면 로그 끝을 보여 주고 종료 코드 1', async () => {
    await writeFile(path.join(dir, 'studio.log'), Array.from({ length: 25 }, (_, index) => `line ${index + 1}`).join('\n'));
    const h = harness({ probe: [down], exec: [OK] });
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'codex', port: 3000 }, h.deps)).toBe(1);
    const text = error.mock.calls.flat().join('\n');
    // 마지막 20줄만 보여 준다(line 6~25)
    expect(text).toContain('line 25');
    expect(text).not.toContain('line 5');
  });
});

describe('runLaunch: 의존성(pnpm-lock.yaml이 바뀌면 띄우기 전에 pnpm install)', () => {
  it('지금 해시가 마지막 설치 표지와 다르면 pnpm install을 먼저 하고 표지를 갱신한다', async () => {
    const h = harness({ probe: [down, health], exec: [OK, { code: 0, stdout: 'installed', stderr: '' }], lockHash: 'abc', installMarker: 'old' });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => `${entry.command} ${entry.args.join(' ')}`)).toEqual(['docker info', 'pnpm install --frozen-lockfile --prefer-offline', CARGO_BUILD]);
    expect(h.markerWrites).toEqual(['abc']);
    expect(h.spawns).toHaveLength(1);
  });

  it('표지에 적힌 적이 없어도(첫 설치) pnpm install을 한다', async () => {
    const h = harness({ probe: [down, health], exec: [OK, OK], lockHash: 'abc' });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => entry.command)).toEqual(['docker', 'pnpm', 'cargo']);
    expect(h.markerWrites).toEqual(['abc']);
  });

  it('지금 해시가 표지와 같으면 설치를 건너뛴다', async () => {
    const h = harness({ probe: [down, health], exec: [OK], lockHash: 'abc', installMarker: 'abc' });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => entry.command)).toEqual(['docker', 'cargo']);
    expect(h.markerWrites).toEqual([]);
    expect(h.spawns).toHaveLength(1);
  });

  it('pnpm-lock.yaml 해시를 읽지 못하면(테스트의 가짜 저장소 등) 의존성 확인을 건너뛴다', async () => {
    const h = harness({ probe: [down, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => entry.command)).toEqual(['docker', 'cargo']);
    expect(h.markerWrites).toEqual([]);
  });

  it('pnpm install이 실패하면 서버를 띄우지 않고 종료 코드 1', async () => {
    const h = harness({ probe: [down], exec: [OK, { code: 1, stdout: '', stderr: 'network error' }], lockHash: 'abc', installMarker: 'old' });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
    expect(h.markerWrites).toEqual([]);
    expect(error.mock.calls.flat().join('\n')).toContain('pnpm install이 실패했습니다');
  });
});

describe('runLaunch: 스테일한 중첩 라우트(데스크톱 셸이 오래된 라우트 표를 잡아내는 확인)', () => {
  it('최상위 라우트는 응답하지만 중첩 라우트가 스테일하면 기존 서버를 죽이고 새로 띄운다', async () => {
    await writeFile(path.join(dir, 'studio.pid'), JSON.stringify({ pid: 555, port: 3000, mode: 'demo' }));
    const h = harness({ probe: [health, stale, health], exec: [OK], alivePids: [555] });
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    // 헬스(/api/health)와 중첩 라우트(/api/health/routes)를 둘 다 확인한다
    expect(h.probes[0]).toBe('http://127.0.0.1:3000/api/health');
    expect(h.probes[1]).toBe('http://127.0.0.1:3000/api/health/routes');
    // 스테일한 기존 프로세스(PID 555)에 SIGTERM을 보내고
    expect(h.killed).toEqual([{ pid: 555, signal: 'SIGTERM' }]);
    // 새로 띄운다(재사용하지 않는다)
    expect(h.spawns).toHaveLength(1);
    expect(log.mock.calls.flat().join('\n')).toContain('라우트 표가 오래된 것 같아');
    expect(JSON.parse(await readFile(path.join(dir, 'studio.pid'), 'utf8'))).toEqual({ pid: 4242, port: 3000, mode: 'local' });
  });

  it('스테일한 서버가 이미 죽어 있으면 죽이지 않고 바로 새로 띄운다', async () => {
    await writeFile(path.join(dir, 'studio.pid'), JSON.stringify({ pid: 555, port: 3000, mode: 'demo' }));
    // alivePids를 주지 않으면 isAlive(555)는 항상 false다
    const h = harness({ probe: [health, stale, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.killed).toEqual([]);
    expect(h.spawns).toHaveLength(1);
  });
});

describe('runLaunch: 떠 있는지와 준비는 /api/health로 본다', () => {
  it('헬스에 b-studio 표지가 있으면 첫 화면(/)을 부르지 않고 재사용한다', async () => {
    const h = harness({ probe: [health, nestedOk] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.probes).toEqual(['http://127.0.0.1:3000/api/health', 'http://127.0.0.1:3000/api/health/routes']);
    expect(h.spawns).toEqual([]);
  });

  it('헬스에 표지가 없으면 다른 프로그램으로 본다(첫 화면은 보지 않는다: 화면이 없다)', async () => {
    for (const probe of [oldHealth, { reachable: true, status: 404, body: 'nope' }]) {
      const h = harness({ probe: [probe, up] });
      const error = vi.spyOn(console, 'error').mockImplementation(() => {});

      expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
      expect(h.probes).toEqual(['http://127.0.0.1:3000/api/health']);
      expect(h.spawns).toEqual([]);
      expect(error.mock.calls.flat().join('\n')).toContain('다른 프로그램');
      error.mockRestore();
    }
  });

  it('새로 띄우면 헬스가 200일 때 준비로 본다(응답만 오고 200이 아니면 더 기다린다)', async () => {
    const h = harness({ probe: [down, { reachable: true, status: 500, body: '' }, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    h.deps.readyTimeoutMs = 10;

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.probes.slice(1)).toEqual(['http://127.0.0.1:3000/api/health', 'http://127.0.0.1:3000/api/health']);
  });

  it('기다리는 동안 지난 시간을 알린다', async () => {
    const h = harness({ probe: [down, down, down, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    h.deps.readyTimeoutMs = 10;
    const waited: number[] = [];

    expect(await runLaunch({ mode: 'local', port: 3000, onWaiting: (ms) => waited.push(ms) }, h.deps)).toBe(0);
    expect(waited).toEqual([0, 1, 2]);
  });
});

describe('runLaunch: 브라우저를 열지 않는다(화면은 터미널 작업대뿐)', () => {
  it('띄운 뒤 터미널 작업대를 안내하고, 브라우저로 여는 길은 안내하지 않는다', async () => {
    const h = harness({ probe: [down, health], exec: [OK] });
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    const text = log.mock.calls.flat().join('\n');
    expect(text).toContain('jangseung desk');
    expect(text).not.toContain('--web');
    expect(text).not.toContain('local-auth');
    expect('open' in h.deps).toBe(false);
  });

  it('serverEnv는 사용자가 정하지 않은 환경 변수만 채운다', async () => {
    const h = harness({ probe: [down, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000, serverEnv: { JANGSEUNG_EXPERIMENTAL: '1', JANGSEUNG_BACKENDS: 'codex' } }, h.deps)).toBe(0);
    expect(h.spawns[0]!.env.JANGSEUNG_EXPERIMENTAL).toBe('1');
    // harness의 사용자 환경에 JANGSEUNG_BACKENDS=kept가 있다
    expect(h.spawns[0]!.env.JANGSEUNG_BACKENDS).toBe('kept');
  });
});

describe('runLaunch: 앞단(Rust) 빌드와 실행 파일(ADR-195 4a)', () => {
  it('띄우기 전에 앞단을 빌드하고(Docker 확인 뒤, 의존성 설치 뒤) 빌드한 실행 파일을 띄운다', async () => {
    const h = harness({ probe: [down, health], exec: [OK, OK], lockHash: 'abc', installMarker: 'old' });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => `${entry.command} ${entry.args.join(' ')}`)).toEqual(['docker info', 'pnpm install --frozen-lockfile --prefer-offline', CARGO_BUILD]);
    expect(h.spawns.map((spawn) => spawn.command)).toEqual(['/repo/target/release/jangseung-server']);
    // pnpm이 아니라 앞단을 직접 띄운다. Node 서버는 앞단이 `--` 뒤의 명령으로 띄운다
    expect(h.spawns[0]!.args).toContain('--');
  });

  it('앞단 빌드가 실패하면 서버를 띄우지 않고 이유를 찍고 종료 코드 1(옛 Node 직접 띄우기로 돌아가지 않는다)', async () => {
    const h = harness({ probe: [down], exec: [OK, { code: 101, stdout: '', stderr: 'error: linker not found' }] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
    const text = error.mock.calls.flat().join('\n');
    expect(text).toContain('앞단');
    expect(text).toContain('linker not found');
    expect(text).toContain('rustup');
  });

  it('빌드가 끝났는데 실행 파일이 없으면 띄우지 않고 종료 코드 1', async () => {
    const h = harness({ probe: [down], exec: [OK], frontMissing: true });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
    expect(error.mock.calls.flat().join('\n')).toContain('/repo/target/release/jangseung-server');
  });

  it('이미 떠 있으면 앞단을 빌드하지 않는다', async () => {
    const h = harness({ probe: [health, nestedOk] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.execs).toEqual([]);
  });
});

describe('runLaunch 설치본 모드(묶음에서 실행)', () => {
  it('pnpm install·cargo build를 부르지 않고, 서버를 절대 경로의 node·tsx로 띄운다', async () => {
    // 잠금 파일이 바뀐 것처럼 보여도(개발 모드라면 설치할 상황) 설치본은 설치하지 않는다
    const h = harness({ probe: [down, health], installed: true, lockHash: 'new', installMarker: 'old' });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3123 }, h.deps)).toBe(0);
    expect(h.execs.map((entry) => `${entry.command} ${entry.args.join(' ')}`)).toEqual(['docker info']);
    expect(h.markerWrites).toEqual([]);
    expect(h.spawns).toHaveLength(1);
    const spawn = h.spawns[0]!;
    expect(spawn.command).toBe('/repo/target/release/jangseung-server');
    expect(spawn.args).toEqual(launchArgs(3123, path.join(dir, 'run'), h.deps.paths.lock, installedServerCommand('/repo', '/app/node/bin/node')));
    expect(spawn.args.slice(spawn.args.indexOf('--') + 1)).toEqual([
      '/app/node/bin/node',
      '/repo/node_modules/tsx/dist/cli.mjs',
      '--tsconfig',
      '/repo/apps/studio/tsconfig.json',
      '/repo/apps/studio/server/main.ts',
    ]);
    expect(spawn.args).not.toContain('pnpm');
    expect(spawn.cwd).toBe('/repo');
  });

  it('예제 폴더를 사용자 데이터 폴더로 정해 서버에 넘기고, 그 폴더를 준비한다(설치 폴더에는 쓰지 않는다)', async () => {
    const h = harness({ probe: [down, health], installed: true });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    const expected = path.join(dir, 'data', 'examples');
    expect(h.examplesPrepared).toEqual([expected]);
    expect(h.spawns[0]!.env.JANGSEUNG_PROJECTS_DIR).toBe(expected);
  });

  it('사용자가 JANGSEUNG_PROJECTS_DIR를 정했으면 그대로 두고 예제를 복사하지 않는다', async () => {
    const h = harness({ probe: [down, health], installed: true, env: { JANGSEUNG_PROJECTS_DIR: '/mine/projects' } });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.examplesPrepared).toEqual([]);
    expect(h.spawns[0]!.env.JANGSEUNG_PROJECTS_DIR).toBe('/mine/projects');
  });

  it('예제를 준비하지 못하면 서버를 띄우지 않고 종료 코드 1', async () => {
    const h = harness({
      probe: [down],
      installed: true,
      prepareExamples: async () => {
        throw new Error('링크라서 거절');
      },
    });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
    expect(errors.mock.calls.flat().join('\n')).toContain('링크라서 거절');
  });

  it('묶음 안에 앞단 실행 파일이 없으면 빌드하지 않고 멈춘다', async () => {
    const h = harness({ probe: [down], installed: true, frontMissing: true });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.execs.map((entry) => entry.command)).toEqual(['docker']);
    expect(h.spawns).toEqual([]);
    expect(errors.mock.calls.flat().join('\n')).toContain('묶음');
  });

  it('개발 모드는 그대로다: 예제를 건드리지 않고 pnpm exec tsx로 띄운다', async () => {
    const h = harness({ probe: [down, health] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.spawns[0]!.args).toEqual(launchArgs(3000, path.join(dir, 'run'), h.deps.paths.lock));
    expect(h.spawns[0]!.args).toContain('pnpm');
    expect(h.spawns[0]!.env.JANGSEUNG_PROJECTS_DIR).toBeUndefined();
  });
});

describe('두 launch가 겹칠 때(#1671, ADR-308)', () => {
  /**
   * 한 데이터 폴더를 두 launch가 함께 본다: spawn한 앞단이 잠금을 쥐고, 일정 횟수 확인이 지나야 /api/health가 답한다.
   * 진짜 잠금처럼 이미 쥔 쪽이 있으면 뒤에 spawn한 앞단은 잠금을 못 잡고 끝난다(Node는 안 뜬다)
   */
  function sharedWorld() {
    const world = { spawned: [] as number[], holder: undefined as number | undefined, probesSinceSpawn: 0, nextPid: 5000, onSpawn: undefined as (() => void) | undefined };
    const make = (): Harness => {
      const h = harness({ exec: [OK, OK] });
      h.deps.probe = async () => {
        if (world.holder === undefined) return down;
        world.probesSinceSpawn += 1;
        return world.probesSinceSpawn > 6 ? health : down;
      };
      h.deps.probeLock = async () => (world.holder === undefined ? { state: 'free' } : { state: 'held', pid: world.holder });
      h.deps.spawn = () => {
        const pid = world.nextPid++;
        world.spawned.push(pid);
        world.holder ??= pid;
        world.onSpawn?.();
        return { pid };
      };
      h.deps.readyTimeoutMs = 50;
      return h;
    };
    return { world, make };
  }

  it('기동 중이라 health가 아직 답하지 않아도 서버를 하나만 띄운다', async () => {
    const { world, make } = sharedWorld();
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});
    // 첫 launch가 앞단을 띄워 잠금을 쥔 바로 그때 둘째를 시작한다. 시간으로 기다리면 첫째가 그 전이거나(둘 다 "잠금 비어 있음"), 이미 health가 답하는 뒤일 수 있다
    const spawned = new Promise<void>((resolve) => (world.onSpawn = resolve));
    const first = runLaunch({ mode: 'local', port: 3000 }, make().deps);
    await spawned;
    expect(world.probesSinceSpawn).toBeLessThanOrEqual(6);
    const second = runLaunch({ mode: 'local', port: 3000 }, make().deps);
    expect(await Promise.all([first, second])).toEqual([0, 0]);
    expect(world.spawned).toHaveLength(1);
  });

  it('잠금이 쥐어져 있으면 도커·빌드도 하지 않고 서버가 답할 때까지만 기다린다', async () => {
    const h = harness({ probe: [down, down, health], lock: [{ state: 'held', pid: 777 }] });
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.spawns).toEqual([]);
    expect(h.execs).toEqual([]);
    expect(log.mock.calls.flat().join('\n')).toContain('PID 777');
  });

  it('잠금을 쥔 서버가 끝내 답하지 않으면 새로 띄우지 않고 종료 코드 1', async () => {
    const h = harness({ probe: [down], lock: [{ state: 'held', pid: 777 }] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
    expect(error.mock.calls.flat().join('\n')).toContain('새로 띄우지 않았습니다');
  });

  it('앞단 실행 파일이 아직 없으면 처음 확인은 건너뛰고 빌드 뒤에 확인한다', async () => {
    const h = harness({ probe: [down, health], exec: [OK, OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    let built = false;
    h.deps.fileExists = async () => built;
    const baseExec = h.deps.exec;
    h.deps.exec = async (command, args) => {
      if (command === 'cargo') built = true;
      return baseExec(command, args);
    };

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.lockProbes).toHaveLength(2);
    expect(h.spawns).toHaveLength(1);
  });

  it('잠금을 판정하지 못하면 알리고 health 판정으로 띄운다(조용히 넘기지 않는다)', async () => {
    const h = harness({ probe: [down, health], lock: [{ state: 'unknown', reason: '잠금 파일을 열지 못했습니다' }, { state: 'unknown', reason: '잠금 파일을 열지 못했습니다' }] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(h.spawns).toHaveLength(1);
    expect(error.mock.calls.flat().join('\n')).toContain('서버 잠금을 판정하지 못해');
  });

  it('띄운 앞단이 준비 전에 끝났고 잠금도 비었으면 90초를 기다리지 않고 바로 로그 끝과 함께 실패한다(#1974)', async () => {
    const h = harness({ probe: [down, down, down, down], childExits: true });
    h.deps.readyTimeoutMs = 90_000;
    h.deps.readyIntervalMs = 1_000;
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    await writeFile(h.deps.paths.log, '[b-studio 앞단] 소켓 경로가 너무 깁니다\n');

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    const text = error.mock.calls.flat().join('\n');
    expect(text).toContain('준비되기 전에 끝났습니다');
    expect(text).toContain('소켓 경로가 너무 깁니다');
    expect(text).not.toContain('90초 안에');
    // 띄우기 전 확인 한 번 + 준비 확인 한 번. 앞단이 살아 있는지는 매 확인마다 보므로 바로 끝난다(전에는 91번)
    expect(h.probes.filter((url) => url.endsWith('/api/health')).length).toBe(2);
  });

  it('띄운 앞단이 끝났어도 다른 서버가 잠금을 쥐었으면(같은 때 다른 launch가 이김) 그 서버를 기다린다', async () => {
    const h = harness({ probe: [down, health], lock: [{ state: 'free' }, { state: 'free' }, { state: 'held', pid: 9001 }, { state: 'held', pid: 9001 }], childExits: true });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect((JSON.parse(await readFile(h.deps.paths.pid, 'utf8')) as { pid: number }).pid).toBe(9001);
  });

  it('띄운 앞단이 끝났는데 잠금을 판정하지 못하면 지금처럼 끝까지 기다린다', async () => {
    const unknown: LockState = { state: 'unknown', reason: '잠금 파일을 열지 못했습니다' };
    const h = harness({ probe: [down, down, down, down, down], lock: [{ state: 'free' }, { state: 'free' }, unknown, unknown, unknown, unknown, unknown], childExits: true });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(error.mock.calls.flat().join('\n')).toContain('초 안에 응답하지 않았습니다');
    // 띄우기 전 확인 한 번 + 준비 확인 네 번(상한 3ms, 1ms 간격)
    expect(h.probes.filter((url) => url.endsWith('/api/health')).length).toBe(5);
  });

  it('띄운 앞단이 잠금 경쟁에서 졌으면 이긴 서버의 pid로 PID 파일을 바로잡는다', async () => {
    // 확인 때는 비었는데 spawn한 4242가 지고, 이긴 서버(9001)가 health에 답한다
    const h = harness({ probe: [down, health], lock: [{ state: 'free' }, { state: 'free' }, { state: 'held', pid: 9001 }] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    const stored = JSON.parse(await readFile(h.deps.paths.pid, 'utf8')) as { pid: number };
    expect(stored.pid).toBe(9001);
  });

  it('내가 띄운 앞단이 잠금을 쥐고 있으면 PID 파일은 그대로다', async () => {
    const h = harness({ probe: [down, health], lock: [{ state: 'free' }, { state: 'free' }, { state: 'held', pid: 4242 }] });
    vi.spyOn(console, 'log').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(0);
    expect(JSON.parse(await readFile(h.deps.paths.pid, 'utf8')) as { pid: number }).toMatchObject({ pid: 4242 });
  });

  it('스테일한 서버를 죽였는데 잠금이 아직 쥐어져 있으면 새로 띄우지 않고 멈춘다', async () => {
    const h = harness({ probe: [health, stale], exec: [OK], alivePids: [555], lock: [{ state: 'held', pid: 555 }] });
    await writeFile(h.deps.paths.pid, JSON.stringify({ pid: 555, port: 3000, mode: 'local' }));
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});

    expect(await runLaunch({ mode: 'local', port: 3000 }, h.deps)).toBe(1);
    expect(h.spawns).toEqual([]);
    expect(error.mock.calls.flat().join('\n')).toContain('아직 끝나지 않아');
  });

  it('앞단 인자에 이 데이터 폴더의 잠금 파일을 넘긴다', async () => {
    const h = harness({ probe: [down, health], exec: [OK] });
    vi.spyOn(console, 'log').mockImplementation(() => {});
    await runLaunch({ mode: 'local', port: 3000 }, h.deps);
    expect(h.spawns[0]?.args).toContain(h.deps.paths.lock);
    expect(h.spawns[0]?.args.indexOf('--lock-file')).toBeGreaterThan(-1);
  });
});
