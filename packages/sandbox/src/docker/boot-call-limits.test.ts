import { chmod, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { LoadedProject } from '@jangseung/spec';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { native } from '../native';
import { LocalDockerProvider } from './compose-provider';
import { readyTimeoutMs } from '../readiness';

/**
 * 켜기의 취소·시간 상한·동시 수(#1545). 진짜 docker는 쓰지 않는다 — 가짜 docker는 명령마다 출력하고(`port`·`exec`는 멈추게 할 수 있다)
 * 시작·끝을 기록하는 셸 스크립트다. 서비스는 `ready`가 없어 `compose port`로 엔드포인트만 읽는다(HTTP 확인 없음).
 */

const dirs: string[] = [];
afterEach(async () => {
  await Promise.all(dirs.splice(0).map((dir) => rm(dir, { recursive: true, force: true })));
});

function projectOf(count: number): LoadedProject {
  const names = Array.from({ length: count }, (_, index) => `svc${index}`);
  return {
    spec: { name: 'orders' },
    root: '/tmp/orders-1545',
    composePath: '/tmp/orders-1545/compose.yaml',
    managed: names.map((name, index) => [name, { template: 'node', path: '.', port: 3000 + index }]),
    composeServices: names,
    sharedVolumes: [],
    external: [],
    publicUrlRefs: [],
  } as unknown as LoadedProject;
}

interface FakeOptions {
  /** `compose port`가 출력하기 전에 멈추는 초 */
  portSeconds?: number;
  /** `compose exec`(프로세스 기준선)가 멈추는 초 */
  execSeconds?: number;
}

/** `compose port`의 시작(S)·끝(E)을 `port-events`에 한 줄씩 남긴다 */
async function fakeDocker({ portSeconds = 0, execSeconds = 0 }: FakeOptions = {}): Promise<{
  dockerBin: string;
  events: () => Promise<string[]>;
  execs: () => Promise<number>;
  execEvents: () => Promise<string[]>;
}> {
  const dir = await mkdtemp(path.join(tmpdir(), 'boot-limits-'));
  dirs.push(dir);
  const events = path.join(dir, 'port-events');
  await writeFile(events, '');
  const execLog = path.join(dir, 'execs');
  await writeFile(execLog, '');
  const bin = path.join(dir, 'docker');
  await writeFile(
    bin,
    `#!/bin/sh
case " $* " in
  *" --no-trunc "*) printf 'm1\\n'; exit 0 ;;
  *" inspect m1 "*) printf '%s\\n' '[{"Id":"m1","Config":{"Labels":{"com.docker.compose.service":"svc0"}},"Mounts":[]}]'; exit 0 ;;
esac
for a in "$@"; do
  case "$a" in
    config) printf '{"services":{}}\\n'; exit 0 ;;
    port) echo S >> "${events}"; sleep ${portSeconds}; echo E >> "${events}"; printf '0.0.0.0:41234\\n'; exit 0 ;;
    exec) echo S >> "${execLog}"; sleep ${execSeconds}; echo E >> "${execLog}"; exit 0 ;;
  esac
done
exit 0
`,
  );
  await chmod(bin, 0o755);
  return {
    dockerBin: bin,
    events: async () => (await readFile(events, 'utf8')).split('\n').filter(Boolean),
    execs: async () => (await readFile(execLog, 'utf8')).split('\n').filter((line) => line === 'S').length,
    execEvents: async () => (await readFile(execLog, 'utf8')).split('\n').filter(Boolean),
  };
}

const peak = (events: string[]) => {
  let running = 0;
  let max = 0;
  for (const event of events) {
    running += event === 'S' ? 1 : -1;
    max = Math.max(max, running);
  }
  return max;
};

describe('모든 서비스가 준비된 뒤의 취소', () => {
  it('준비가 끝난 직후 취소하면 켜기는 성공이 아니라 취소로 끝난다', async () => {
    const { dockerBin, execs } = await fakeDocker();
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(projectOf(1));
    const controller = new AbortController();
    const started = sandbox.start({
      signal: controller.signal,
      onStatus: (event) => {
        if (event.phase === 'ready') controller.abort();
      },
    });
    await expect(started).rejects.toThrow();
    expect(controller.signal.aborted).toBe(true);
    // 취소된 뒤에는 프로세스 기준선을 읽는 `exec`도 띄우지 않는다
    expect(await execs()).toBe(0);
  });

  it('서비스 다시 켜기(restart)도 준비가 끝난 직후 취소하면 성공으로 돌아오지 않는다', async () => {
    const { dockerBin, execs } = await fakeDocker();
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(projectOf(1));
    const controller = new AbortController();
    const restarted = sandbox.restart('svc0', {
      signal: controller.signal,
      onStatus: (event) => {
        if (event.phase === 'ready') controller.abort();
      },
    });
    await expect(restarted).rejects.toThrow();
    expect(await execs()).toBe(0);
  });

  it('프로세스 기준선을 읽는 중 취소하면 멈춘 exec를 기다리지 않고 취소로 끝난다', async () => {
    const { dockerBin } = await fakeDocker({ execSeconds: 4 });
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(projectOf(1));
    const stats = vi.spyOn(sandbox, 'stats');
    const controller = new AbortController();
    setTimeout(() => controller.abort(), 700);
    const began = Date.now();
    await expect(sandbox.start({ signal: controller.signal, onBootNetwork: () => {} })).rejects.toThrow();
    expect(Date.now() - began).toBeLessThan(3_000);
    // 기준선을 읽다 취소됐으면 그 뒤 단계(기동 네트워크 읽기)로 가지 않는다
    expect(stats).not.toHaveBeenCalled();
  }, 10_000);

  it('마지막 단계(기동 네트워크 보고) 중에 취소돼도 성공으로 돌아오지 않는다', async () => {
    const { dockerBin } = await fakeDocker();
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(projectOf(1));
    const controller = new AbortController();
    vi.spyOn(sandbox, 'stats').mockImplementation(async () => {
      controller.abort();
      return [];
    });
    await expect(sandbox.start({ signal: controller.signal, onBootNetwork: () => {} })).rejects.toThrow();
  });
});

describe('서비스 준비 확인의 동시 수', () => {
  it('서비스가 많아도 준비 확인은 동시에 4개까지만 돈다', async () => {
    const { dockerBin, events } = await fakeDocker({ portSeconds: 0.3 });
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(projectOf(9));
    await expect(sandbox.start()).resolves.toHaveLength(9);
    const seen = await events();
    expect(seen.filter((event) => event === 'S')).toHaveLength(9);
    expect(peak(seen)).toBe(4);
  }, 20_000);

  it('준비 뒤 프로세스 기준선 읽기(exec)도 동시에 4개까지만 돈다', async () => {
    const { dockerBin, execEvents } = await fakeDocker({ execSeconds: 0.3 });
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(projectOf(9));
    await expect(sandbox.start()).resolves.toHaveLength(9);
    const seen = await execEvents();
    expect(seen.filter((event) => event === 'S')).toHaveLength(9);
    expect(peak(seen)).toBe(4);
  }, 20_000);
});

describe('ready.timeoutSeconds의 실행 시점 상한', () => {
  it('3600초를 넘는 값은 3600초로 자른다', () => {
    expect(readyTimeoutMs(1)).toBe(1_000);
    expect(readyTimeoutMs(900)).toBe(900_000);
    expect(readyTimeoutMs(3_600)).toBe(3_600_000);
    expect(readyTimeoutMs(3_601)).toBe(3_600_000);
    expect(readyTimeoutMs(1_000_000)).toBe(3_600_000);
    expect(readyTimeoutMs(Number.POSITIVE_INFINITY)).toBe(3_600_000);
    expect(readyTimeoutMs(Number.NaN)).toBe(3_600_000);
  });
});

describe('provider가 준비 확인에 넘기는 제한 시간', () => {
  it('ready.timeoutSeconds가 3600을 넘어도 Rust에는 3600초(3600000ms)까지만 넘긴다', async () => {
    const { dockerBin } = await fakeDocker();
    const project = projectOf(1);
    (project.managed[0]![1] as { ready?: unknown }).ready = { path: '/', expectStatus: 200, timeoutSeconds: 1_000_000 };
    const sandbox = await new LocalDockerProvider({ dockerBin }).create(project);
    const seen: number[] = [];
    const spy = vi.spyOn(native, 'awaitReadyOnce').mockImplementation(async (input) => {
      seen.push(input.timeoutMs);
      return { kind: 'ready', port: 41234, historyJson: '[]', exitCode: 0, stderr: '', atTop: false } as never;
    });
    try {
      await sandbox.start();
    } finally {
      spy.mockRestore();
    }
    expect(seen).toEqual([3_600_000]);
  });
});
