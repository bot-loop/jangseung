import { execFile } from 'node:child_process';
import { readFile, rm } from 'node:fs/promises';
import { homedir } from 'node:os';
import { pickCachePath } from '@jangseung/spec/data-dirs';
import path from 'node:path';
import { createInterface } from 'node:readline/promises';
import { deskExecDir } from '../desk/exec-socket';
import { runningShells, type RunningShells } from '../desk/shell-keep';
import { isOwnSocket, socketFetch, studioSocketPath } from '../studio-socket';
import { isAlive } from './launch';

export interface StopDeps {
  platform: NodeJS.Platform;
  paths: { pid: string; /** 앞단이 듣는 유닉스 소켓(ADR-381) */ socket: string };
  /** 프로세스가 살아 있는지 */
  isAlive: (pid: number) => boolean;
  /** 분리해 띄운 프로세스 그룹에 신호를 보낸다 */
  killGroup: (pid: number, signal: NodeJS.Signals) => void;
  /** 프로세스 명령줄(ps). 읽지 못하면 빈 문자열 */
  commandLine: (pid: number) => Promise<string>;
  /** http 확인. socket을 주면 그 유닉스 소켓으로 묻는다 */
  probe: (url: string, socket?: string) => Promise<{ reachable: boolean }>;
}

interface PidInfo {
  pid?: number;
  port?: number;
  mode?: string;
}

/**
 * `ps`의 명령줄이 launch가 띄운 앞단 실행 파일(`.../jangseung-server <인자>`)인지. 첫 낱말이 그 이름으로 끝날 때만 맞다 —
 * `vim .../jangseung-server`나 `not-jangseung-server`는 아니다. 경로에 공백이 있으면 맞지 않는 쪽(죽이지 않는 쪽)으로 틀린다
 */
export function isFrontCommand(command: string): boolean {
  // 옛 이름(bstudio-server)은 이름 바꾸기 4단계 전에 띄운 서버다: 업그레이드 뒤에도 멈출 수 있게 같은 꼴로만 받는다
  return /^\s*(?:\S*\/)?(?:jangseung|bstudio)-server(?:\s|$)/.test(command);
}

/**
 * `jangseung launch`가 띄운 스튜디오를 멈춘다. PID 파일의 프로세스 그룹에 SIGTERM을 보내고 파일을 지운다.
 * 다른 프로세스를 죽이지 않도록, PID 파일의 포트가 응답하거나 명령줄이 앞단 실행 파일일 때만 죽인다.
 */
export async function runStop(deps: StopDeps, options: { json?: boolean } = {}): Promise<number> {
  const json = options.json === true;
  // 진행 안내는 --json일 때 stderr로 보낸다. stdout에는 {"stopped":…} 한 줄만 남긴다
  const say = (text: string) => (json ? console.error(text) : console.log(text));
  const finish = (stopped: boolean, code = 0): number => {
    if (json) console.log(JSON.stringify({ stopped }));
    return code;
  };

  const raw = await readFile(deps.paths.pid, 'utf8').catch(() => undefined);
  if (raw === undefined) {
    say('떠 있는 스튜디오가 없습니다');
    return finish(false);
  }

  let info: PidInfo;
  try {
    info = JSON.parse(raw) as PidInfo;
  } catch {
    await rm(deps.paths.pid, { force: true });
    say('PID 파일을 읽지 못해 지웠습니다');
    return finish(false);
  }

  const pid = info.pid;
  if (pid === undefined || !deps.isAlive(pid)) {
    await rm(deps.paths.pid, { force: true });
    say('스튜디오가 이미 종료돼 있습니다. PID 파일만 지웠습니다');
    return finish(false);
  }

  // 다른 프로세스를 죽이지 않도록 스튜디오인지 확인한다: 그 포트(포트를 열지 않은 서버면 소켓)가 응답하거나 명령줄이 앞단(jangseung-server) 실행 파일이어야 한다
  const responding = info.port ? (await deps.probe(`http://127.0.0.1:${info.port}/`)).reachable : info.port === 0 && (await deps.probe('http://localhost/', deps.paths.socket)).reachable;
  const command = await deps.commandLine(pid);
  if (!responding && !isFrontCommand(command)) {
    await rm(deps.paths.pid, { force: true });
    say('PID 파일의 프로세스가 스튜디오가 아닌 것 같아 죽이지 않고 PID 파일만 지웠습니다');
    return finish(false);
  }

  try {
    deps.killGroup(pid, 'SIGTERM');
  } catch (error) {
    console.error(`프로세스 ${pid}를 멈추지 못했습니다: ${error instanceof Error ? error.message : String(error)}`);
    return finish(false, 1);
  }

  await rm(deps.paths.pid, { force: true });
  say(`스튜디오를 멈췄습니다 (PID ${pid})`);
  return finish(true);
}

/** 실제 환경에서 도는 stop deps. detached로 띄운 자식은 PID가 곧 프로세스 그룹 id라 -pid로 보낸다 */
export function createStopDeps(env: NodeJS.ProcessEnv = process.env): StopDeps {
  const launchDir = pickCachePath(env.HOME ?? homedir(), 'launch');
  return {
    platform: process.platform,
    paths: { pid: path.join(launchDir, 'studio.pid'), socket: studioSocketPath(path.join(launchDir, 'run')) },
    isAlive,
    killGroup: (pid, signal) => {
      process.kill(-pid, signal);
    },
    commandLine: (pid) =>
      new Promise((resolve) => {
        execFile('ps', ['-o', 'command=', '-p', String(pid)], { maxBuffer: 1024 * 1024 }, (_error, stdout) => resolve(stdout ?? ''));
      }),
    probe: async (url, socket) => {
      try {
        const signal = AbortSignal.timeout(5_000);
        if (socket === undefined) await fetch(url, { redirect: 'manual', signal });
        else if (isOwnSocket(socket)) await (await socketFetch(socket, new URL(url).pathname, { signal })).body?.cancel();
        else return { reachable: false };
        return { reachable: true };
      } catch {
        return { reachable: false };
      }
    },
  };
}

export interface StopShellsDeps {
  /** desk를 나가도 도는 셸. 든 프로세스가 없으면 undefined */
  running: () => Promise<RunningShells | undefined>;
  /** 터미널에서 묻는다. 물을 수 없는 자리면 없다 */
  ask?: (question: string) => Promise<boolean>;
}

/** desk를 나가도 도는 셸(ADR-380)까지 끝낼지 묻는다. 물을 수 없으면 그대로 두고 수만 알린다 */
export async function stopShells({ running, ask }: StopShellsDeps): Promise<number> {
  const shells = await running();
  if (!shells) return 0;
  try {
    return shells.count === 0 ? 0 : await offer(shells, ask);
  } finally {
    // 열어 둔 연결이 있으면 이 명령이 끝나지 않는다
    shells.close();
  }
}

async function offer(shells: RunningShells, ask: StopShellsDeps['ask']): Promise<number> {
  const note = `desk에서 연 셸 ${shells.count}개가 계속 돌고 있습니다`;
  if (!ask) {
    console.error(`${note}. 끝내려면 터미널에서 jangseung stop을 치거나 desk에서 Ctrl-b x로 칸을 비우세요`);
    return 0;
  }
  if (!(await ask(`${note}. 셸도 끝낼까요? 셸에서 돌던 것도 함께 끝납니다`))) {
    console.error('셸은 그대로 두었습니다. 다시 jangseung을 치면 이어집니다');
    return 0;
  }
  if (await shells.stop()) {
    console.error(`셸 ${shells.count}개를 끝냈습니다`);
    return 0;
  }
  console.error('셸을 끝내지 못했습니다(셸을 든 프로세스가 답하지 않습니다)');
  return 1;
}

/** 되돌릴 수 없는 일이라 그냥 Enter는 아니요다 */
async function askNoYes(question: string): Promise<boolean> {
  const prompt = createInterface({ input: process.stdin, output: process.stderr });
  try {
    return ['y', 'yes', '예', 'ㅛ'].includes((await prompt.question(`${question} [y/N] `)).trim().toLowerCase());
  } finally {
    prompt.close();
  }
}

/** CLI 진입점 */
export async function stop(options: { json?: boolean } = {}): Promise<number> {
  const code = await runStop(createStopDeps(), options);
  const canAsk = !options.json && process.stdin.isTTY && process.stderr.isTTY;
  const shells = await stopShells({ running: () => runningShells(deskExecDir(process.env)), ...(canAsk ? { ask: askNoYes } : {}) });
  return code || shells;
}
