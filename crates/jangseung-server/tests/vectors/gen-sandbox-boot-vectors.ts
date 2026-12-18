/**
 * 샌드박스 켜기 벡터 생성기(ADR-264, #1544). 기대값은 진짜 TS(`LocalDockerProvider.create` → `LocalDockerSandbox.start`)가 만든다. 손으로 쓰지 않는다.
 *
 * 사례마다 임시 폴더에 프로젝트(studio.yaml·compose.yaml)를 만들고, **가짜 docker**(`boot-fake-docker.sh`)를 PATH와 `dockerBin`에 두고 같은 일을 시킨 뒤
 *  - docker 호출 열(인자 배열과 환경, 가짜 docker가 호출 순서대로 기록한 것)
 *  - 서비스 상태 알림 열(`onStatus`), 일시 오류 재시도 알림(`onTransientRetry`), 부팅 네트워크(`onBootNetwork`)
 *  - 성공이면 엔드포인트, 실패면 오류 글·플랫폼 표시·오류 이름
 * 을 적는다. 흔들리는 값(샌드박스 id, 임시 경로, 작업 폴더 이름, HTTP 시험 서버의 포트, 확인 시각)은 자리표시자로 바꾼다.
 * Rust(`tests/engine_sandbox_boot.rs`)가 같은 사례를 같은 가짜 docker로 돌려 같은 값이 나오는지 견준다.
 *
 * 정규화(순서가 정해진 것과 아닌 것, Node 코드를 읽어 정했다 — 같은 규칙을 Rust 시험도 쓴다):
 *  - 정해진 것: 알림 시작 → build → up(만들기→확인→시작→확인, 포트 충돌 재시도 포함) → 서비스별 준비 확인 → 프로세스 기준선 → stats. 앞 단계는 뒤 단계보다 먼저 끝난다
 *    (`await`로 이어져 있다). 한 서비스의 준비 확인 호출은 그 서비스 안에서 순서가 있다.
 *  - 정해지지 않은 것: 서비스 사이의 준비 확인 호출과 알림(`Promise.all`이 동시에 돌린다), 서비스 사이의 기준선 `exec`.
 *    그래서 서비스 이름이 붙는 호출(`port`·`ps --format`·`logs`·`exec -T`)이 이어진 구간은 (구간 종류, 서비스 순서)로 안정 정렬하고
 *    (서비스 안의 순서는 그대로), 알림은 처음의 `starting`·`off` 묶음 뒤를 서비스 순서로 안정 정렬한다. 확인 알림의 시각(`at`)은 뺀다.
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-sandbox-boot-vectors.ts
 * 진짜 docker를 부르지 않는다: PATH 맨 앞이 가짜인지 시작할 때 확인하고 아니면 멈춘다. 임시 폴더만 쓴다.
 */
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const HERE = import.meta.dirname;
const OUT = process.env.VECTOR_OUT ?? path.join(HERE, 'sandbox-boot-vectors.json');
const FAKE_SCRIPT = path.join(HERE, 'boot-fake-docker.sh');

const root = realpathSync(mkdtempSync(path.join(tmpdir(), 'bootvec-')));
const binDir = path.join(root, 'bin');
const ansDir = path.join(binDir, 'ans');
for (const dir of [binDir, ansDir, path.join(root, 'tmp'), path.join(root, 'home'), path.join(root, 'assets')]) mkdirSync(dir, { recursive: true });
const fakeDocker = path.join(binDir, 'docker');
copyFileSync(FAKE_SCRIPT, fakeDocker);
chmodSync(fakeDocker, 0o755);

const BASE_ENV: Record<string, string> = {
  PATH: `${binDir}:/usr/bin:/bin`,
  HOME: path.join(root, 'home'),
  TMPDIR: path.join(root, 'tmp'),
  DOCKER_HOST: 'unix:///fake/docker.sock',
  COMPOSE_PROFILES: 'a',
  LC_ALL: 'C',
  GITHUB_TOKEN: 'ghp_must_not_leak_to_docker',
};
for (const key of Object.keys(process.env)) delete process.env[key];
Object.assign(process.env, BASE_ENV);
const found = spawnSync('sh', ['-c', 'command -v docker'], { env: process.env, encoding: 'utf8' }).stdout.trim();
if (found !== fakeDocker) {
  console.error(`PATH의 docker가 가짜가 아닙니다(${found}). 진짜 docker를 부를 수 있어 멈춥니다`);
  process.exit(1);
}

const { loadProject } = await import('../../../../packages/spec/src/index');
const { LocalDockerProvider } = await import('../../../../packages/sandbox/src/docker/compose-provider');

// ───────────────────────── 준비 확인용 HTTP 시험 서버 ─────────────────────────

let httpStatus = 200;
const server = http.createServer((_request, response) => {
  response.statusCode = httpStatus;
  response.end('ok');
});
await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
const httpPort = (server.address() as { port: number }).port;

// ───────────────────────── 정규화 ─────────────────────────

const ID_RE = /studio-[a-z][a-z0-9-]*-[0-9a-f]{6}/g;
const WD_RE = /b-studio-[a-z0-9]{6}([^a-z0-9-]|$)/g;

function normalize(text: string): string {
  return text
    .split(root)
    .join('<ROOT>')
    .split(process.cwd())
    .join('<CWD>')
    .replace(WD_RE, '<WD>$1')
    .replace(ID_RE, '<ID>')
    .split(`127.0.0.1:${httpPort}`)
    .join('127.0.0.1:<HTTP>');
}

interface RecordedCall {
  args: string[];
  env: string[];
}

function readCalls(): RecordedCall[] {
  const file = path.join(binDir, 'calls.log');
  if (!existsSync(file)) return [];
  return readFileSync(file, 'utf8')
    .split('\n')
    .filter((line) => line !== '')
    .map((line) => {
      const [argsPart = '', envPart = ''] = line.split('\x1d');
      const args = argsPart.split('\x1f');
      args.pop();
      const env = envPart.split('\x1f');
      env.pop();
      return { args: args.map((arg) => normalize(arg.replaceAll('\x1e', '\n'))), env };
    });
}

const EDGE = 'b-studio-edge';

/** 서비스 이름이 붙는 호출의 (구간 종류, 서비스 이름). 붙지 않으면 undefined */
function tagOf(args: string[], managed: string[]): { phase: number; index: number } | undefined {
  const rest = args[0] === 'compose' ? stripComposeOptions(args) : undefined;
  if (!rest) return undefined;
  const [verb, ...tail] = rest;
  const last = tail[tail.length - 1] ?? '';
  if (verb === 'port') return { phase: 1, index: Number(last) - 20000 };
  if (verb === 'ps' && tail.includes('--format')) return { phase: 1, index: managed.indexOf(last) };
  if (verb === 'logs') return { phase: 1, index: last === EDGE ? managed.length : managed.indexOf(last) };
  if (verb === 'exec') return { phase: 2, index: managed.indexOf(tail[tail.indexOf('-T') + 1] ?? '') };
  return undefined;
}

function stripComposeOptions(args: string[]): string[] {
  let i = 1;
  while (i < args.length && ['--project-name', '--project-directory', '--file', '--profile'].includes(args[i]!)) i += 2;
  return args.slice(i);
}

/** 서비스 이름이 붙는 호출이 이어진 구간을 (구간 종류, 서비스 순서)로 안정 정렬한다 */
function normalizeCalls(calls: string[][], managed: string[]): string[][] {
  const out: string[][] = [];
  let run: Array<{ call: string[]; tag: { phase: number; index: number } }> = [];
  const flush = () => {
    run.sort((a, b) => a.tag.phase - b.tag.phase || a.tag.index - b.tag.index);
    out.push(...run.map((item) => item.call));
    run = [];
  };
  for (const call of calls) {
    const tag = tagOf(call, managed);
    if (tag) run.push({ call, tag });
    else {
      flush();
      out.push(call);
    }
  }
  flush();
  return out;
}

// ───────────────────────── 사례 ─────────────────────────

interface ServiceDef {
  name: string;
  port: number;
  /** 준비 확인(없으면 엔드포인트만 읽는다) */
  ready?: { path: string; expectStatus?: number; timeoutSeconds?: number };
}

function projectFiles(services: ServiceDef[], urlRef = false): Record<string, string> {
  const studio = [
    'version: 1',
    'name: shop',
    'services:',
    ...services.flatMap((service) => [
      `  ${service.name}:`,
      '    source: managed',
      '    template: nextjs',
      `    path: ${service.name}`,
      `    port: ${service.port}`,
      '    preview: browser',
      ...(service.ready
        ? ['    ready:', `      path: ${service.ready.path}`, ...(service.ready.expectStatus ? [`      expectStatus: ${service.ready.expectStatus}`] : []), ...(service.ready.timeoutSeconds ? [`      timeoutSeconds: ${service.ready.timeoutSeconds}`] : [])]
        : []),
    ]),
  ].join('\n');
  const compose = [
    'services:',
    ...services.flatMap((service, index) => [
      `  ${service.name}:`,
      '    image: busybox:1.37',
      ...(urlRef && index === 0 ? ['    environment:', '      API_URL: "${b-studio:services.' + (services[1]?.name ?? 'api') + '.publicUrl}"'] : []),
    ]),
  ].join('\n');
  return { 'studio.yaml': `${studio}\n`, 'compose.yaml': `${compose}\n` };
}

const WEB: ServiceDef = { name: 'web', port: 3000 };
const API: ServiceDef = { name: 'api', port: 8080 };
const READY = { path: '/health', expectStatus: 200 };

interface Scenario {
  name: string;
  files: Record<string, string>;
  /** 서비스 선택(`start`의 `services`). 없으면 모든 서비스 */
  services?: string[];
  /** 준비 정책(시험용 짧은 간격). 서비스의 `ready.timeoutSeconds`가 우선한다 */
  readiness?: { intervalMs: number };
  /** 준비 확인 서버의 답 */
  httpStatus?: number;
  /** 답 파일(`ans/` 아래, 가짜 docker의 키 규칙). 기본 답은 `defaultAnswers`가 채운다 */
  answers?: Record<string, string>;
  /** 호출 열을 견주지 않는다(취소가 먼저 걸려 자식을 띄웠는지가 경합이다) */
  ignoreCalls?: boolean;
  /** 취소를 거는 때. `call`은 그 단어가 든 호출이 기록되면, `event`는 그 알림이 나오면, `before`는 시작 전에 */
  cancel?: { call: string } | { service: string; phase: string } | { before: true };
}

const READY_WEB: ServiceDef = { ...WEB, ready: READY };

const scenarios: Scenario[] = [
  { name: '성공: 서비스 하나(선택 없음 → 전체 up)', files: projectFiles([WEB]) },
  { name: '성공: 서비스 하나, 선택을 줬다(--no-deps와 edge)', files: projectFiles([WEB]), services: ['web'] },
  { name: '성공: 서비스 둘, 준비 확인 둘', files: projectFiles([{ ...WEB, ready: READY }, { ...API, ready: READY }]), services: ['web', 'api'], readiness: { intervalMs: 100 } },
  { name: '선택에서 빠진 서비스는 off로 알린다', files: projectFiles([WEB, API]), services: ['web'] },
  { name: '선택이 비면 build를 부르지 않고 edge만 올린다', files: projectFiles([WEB, API]), services: [] },
  {
    name: 'build 실패',
    files: projectFiles([WEB]),
    services: ['web'],
    answers: { 'build.code': '1', 'build.err': 'failed to solve: process "/bin/sh -c npm ci" did not complete successfully: exit code: 1\n' },
  },
  {
    name: 'docker 데몬에 닿지 못한다(플랫폼 실패)',
    files: projectFiles([WEB]),
    services: ['web'],
    answers: { 'build.code': '1', 'build.err': 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n' },
  },
  {
    name: '컨테이너 정책 위반: 확인 단계에서 지우고 시작하지 않는다',
    files: projectFiles([WEB]),
    services: ['web'],
    answers: { 'inspect.1.out': 'PRIVILEGED' },
  },
  {
    name: '준비 시간 초과',
    files: projectFiles([{ ...WEB, ready: { path: '/health', expectStatus: 200, timeoutSeconds: 1 } }]),
    services: ['web'],
    httpStatus: 500,
  },
  {
    name: '컨테이너가 죽어 앱 로그와 egress 기록을 이유에 붙인다',
    files: projectFiles([READY_WEB]),
    services: ['web'],
    answers: {
      'state.web.out': '{"Service":"web","State":"exited"}\n',
      'logs.web.out': 'web-1  | 2026-12-01T00:00:00.123456789Z starting\nweb-1  | 2026-12-01T00:00:01.000000000Z Error: listen EADDRINUSE: address already in use :::3000\n',
      'logs.b-studio-edge.out': 'b-studio-edge-1  | 2026-12-01T00:00:00.500000000Z {"edge":"egress","decision":"deny","host":"example.com","port":443,"reason":"not allowed","at":"2026-12-01T00:00:00.500Z"}\n',
    },
  },
  {
    name: '일시 오류로 죽으면 한 번만 다시 만든다',
    files: projectFiles([READY_WEB]),
    services: ['web'],
    readiness: { intervalMs: 100 },
    answers: {
      'state.web.1.out': '{"Service":"web","State":"exited"}\n',
      'logs.web.out': 'web-1  | 2026-12-01T00:00:01.000000000Z Error: ETXTBSY: text file busy, spawn ./node_modules/.bin/next\n',
    },
  },
  {
    name: '포트 충돌이면 포트를 다시 뽑고 한 번 더 한다',
    files: projectFiles([WEB, API], true),
    answers: { 'composestart.1.code': '1', 'composestart.1.err': 'Bind for 0.0.0.0:41000 failed: port is already allocated\n' },
  },
  {
    name: '포트 충돌이 계속되면 세 번 뒤 포기한다',
    files: projectFiles([WEB, API], true),
    answers: { 'composestart.code': '1', 'composestart.err': 'Bind for 0.0.0.0:41000 failed: port is already allocated\n' },
  },
  {
    name: '한 서비스가 준비에 실패하면 나머지 확인을 멈춘다',
    files: projectFiles([{ ...WEB, ready: { path: '/health', expectStatus: 201 } }, { ...API, ready: READY }]),
    services: ['web', 'api'],
    answers: {
      // api는 web의 첫 확인이 시작된 뒤에 죽은 것으로 답한다(두 서비스의 시작 순서에 기대지 않으려고)
      'state.api.out': '{"Service":"api","State":"exited"}\n',
      'state.api.sh': 'while [ ! -f "$D/n.state.web" ]; do sleep 0.02; done\n',
      'logs.api.out': 'api-1  | 2026-12-01T00:00:01.000000000Z Error: boom\n',
    },
  },
  { name: '취소: build 도중', files: projectFiles([WEB]), services: ['web'], answers: { 'build.hang': '' }, cancel: { call: 'build' } },
  {
    name: '취소: 준비 확인 도중',
    files: projectFiles([{ ...WEB, ready: { path: '/health', expectStatus: 201 } }]),
    services: ['web'],
    cancel: { service: 'web', phase: 'probing' },
  },
  { name: '취소: 이미 취소된 채로 시작', files: projectFiles([WEB]), services: ['web'], cancel: { before: true }, ignoreCalls: true },
  {
    name: 'stats를 읽지 못해도 켜기는 성공하고 부팅 네트워크만 빠진다',
    files: projectFiles([WEB]),
    services: ['web'],
    answers: { 'statslist.code': '1', 'statslist.err': 'Cannot connect to the Docker daemon\n' },
  },
];

// ───────────────────────── 가짜 docker의 기본 답 ─────────────────────────

function containerJson(id: string, service: string, options: { privileged?: boolean } = {}): unknown {
  const network = '@ID@_b-studio-sandbox';
  return {
    Id: id,
    Name: `/${id}`,
    Config: { Labels: { 'com.docker.compose.service': service } },
    HostConfig: { NetworkMode: network, Memory: 0, NanoCpus: 0, ...(options.privileged ? { Privileged: true } : {}) },
    NetworkSettings: { Networks: { [network]: {} } },
    State: { Status: 'running', ExitCode: 0, OOMKilled: false, StartedAt: '2026-12-01T00:00:00Z' },
    RestartCount: 0,
    Mounts: [],
  };
}

function defaultAnswers(scenario: Scenario, managed: string[]): Record<string, string> {
  const selected = scenario.services ?? managed;
  const upServices = [...selected.filter((name) => managed.includes(name)), EDGE];
  const ids = upServices.map((_, index) => `c${index + 1}`);
  const answers: Record<string, string> = {
    // 프로젝트 파일만 읽은 `compose config`라 플랫폼 edge는 없다(있으면 켜기 전에 거절한다, #1918)
    'config.out': JSON.stringify({ name: 'x', services: Object.fromEntries(managed.map((name) => [name, {}])) }),
    'list.out': `${ids.join('\n')}\n`,
    'inspect.out': JSON.stringify(upServices.map((name, index) => containerJson(ids[index]!, name))),
    'statslist.out': `${ids.join('\n')}\n`,
    'stats.out': `${ids.map((id, index) => JSON.stringify({ Name: id, CPUPerc: '0.50%', MemUsage: '10MiB / 1GiB', NetIO: `${index + 1}.5kB / ${index + 2}kB` })).join('\n')}\n`,
  };
  managed.forEach((name, index) => {
    answers[`state.${name}.out`] = `{"Service":"${name}","State":"running"}\n`;
    answers[`port.${20000 + index}.out`] = '0.0.0.0:@HTTP@\n';
    answers[`exec.${name}.out`] = '20 500 sleep 100\n3 40 sh\n';
  });
  const merged = { ...answers, ...scenario.answers };
  if (merged['inspect.1.out'] === 'PRIVILEGED') {
    merged['inspect.1.out'] = JSON.stringify(upServices.map((name, index) => containerJson(ids[index]!, name, { privileged: name === upServices[0] })));
  }
  return merged;
}

// ───────────────────────── 실행 ─────────────────────────

function clearDir(dir: string): void {
  for (const name of readdirSync(dir)) rmSync(path.join(dir, name), { recursive: true, force: true });
}

interface RecordedEvent {
  kind: 'status' | 'retry' | 'bootNetwork';
  [key: string]: unknown;
}

function describeEvent(event: unknown): RecordedEvent {
  return JSON.parse(normalize(JSON.stringify(event))) as RecordedEvent;
}

async function quiet(): Promise<void> {
  // 호출 기록이 200ms 동안 늘지 않으면 끝난 것으로 본다(실패로 돌려준 뒤에도 멈추는 중인 호출이 있다)
  let size = -1;
  for (let i = 0; i < 100; i++) {
    const file = path.join(binDir, 'calls.log');
    const now = existsSync(file) ? statSync(file).size : 0;
    if (now === size) return;
    size = now;
    await sleep(200);
  }
}

let lastAnswers: Record<string, string> = {};

async function run(scenario: Scenario) {
  const projectDir = path.join(root, 'proj');
  clearDir(path.join(root, 'tmp'));
  clearDir(path.join(root, 'assets'));
  rmSync(projectDir, { recursive: true, force: true });
  mkdirSync(projectDir, { recursive: true });
  for (const [name, text] of Object.entries(scenario.files)) writeFileSync(path.join(projectDir, name), text);

  const loaded = await loadProject(projectDir);
  const managed = loaded.managed.map(([name]) => name);
  // 만들기까지는 기본 답만 쓴다(만들기가 부르는 것은 compose config뿐이다)
  clearDir(ansDir);
  rmSync(path.join(binDir, 'calls.log'), { force: true });
  for (const name of readdirSync(binDir).filter((file) => file.startsWith('n.'))) rmSync(path.join(binDir, name));
  writeFileSync(path.join(binDir, 'http.port'), String(httpPort));
  httpStatus = scenario.httpStatus ?? 200;
  const answers = defaultAnswers(scenario, managed);
  lastAnswers = answers;
  writeFileSync(path.join(ansDir, 'config.out'), answers['config.out']!);

  const provider = new LocalDockerProvider({
    dockerBin: fakeDocker,
    evaluationAssetRoot: path.join(root, 'assets'),
    dependencyPollMs: 20,
    ...(scenario.readiness ? { readiness: scenario.readiness } : {}),
  });
  const sandbox = await provider.create(loaded, {});
  writeFileSync(path.join(binDir, 'sandbox.id'), sandbox.id);

  // 켜기가 부르는 호출만 기록하도록 만들기의 흔적을 지우고, 켜기의 답을 둔다
  rmSync(path.join(binDir, 'calls.log'), { force: true });
  for (const name of readdirSync(binDir).filter((file) => file.startsWith('n.'))) rmSync(path.join(binDir, name));
  for (const [name, text] of Object.entries(answers)) writeFileSync(path.join(ansDir, name), text);
  const overrideFile = path.join(root, 'tmp', readdirSync(path.join(root, 'tmp'))[0] ?? '', 'compose.override.yaml');
  const overrideBefore = existsSync(overrideFile) ? readFileSync(overrideFile, 'utf8') : '';

  const controller = new AbortController();
  const events: RecordedEvent[] = [];
  const cancel = scenario.cancel;
  if (cancel && 'before' in cancel) controller.abort();
  const watcher =
    cancel && 'call' in cancel
      ? (async () => {
          for (let i = 0; i < 500 && !controller.signal.aborted; i++) {
            if (readCalls().some((call) => call.args.includes(cancel.call))) {
              controller.abort();
              return;
            }
            await sleep(20);
          }
        })()
      : undefined;

  const result: Record<string, unknown> = {};
  try {
    const endpoints = await sandbox.start({
      signal: controller.signal,
      ...(scenario.services ? { services: scenario.services } : {}),
      onStatus: (event) => {
        events.push({ kind: 'status', ...describeEvent(event) });
        if (cancel && 'phase' in cancel && event.service === cancel.service && event.phase === cancel.phase) controller.abort();
      },
      onTransientRetry: (event) => events.push({ kind: 'retry', ...event }),
      onBootNetwork: (network) => events.push({ kind: 'bootNetwork', network: describeEvent(network) as unknown as never }),
    });
    result.ok = endpoints.map((endpoint) => describeEvent(endpoint));
  } catch (error) {
    const failure = error as Error & { platform?: boolean };
    result.error = { name: failure.name, message: normalize(failure.message), platform: failure.platform === true };
  }
  await watcher;
  await quiet();

  // 정규화: 처음의 starting·off 묶음 뒤의 알림을 서비스 순서로 안정 정렬한다(bootNetwork는 맨 뒤)
  const headCount = events.slice(0, managed.length).every((event) => event.kind === 'status' && (event.phase === 'starting' || event.phase === 'off')) ? managed.length : 0;
  const serviceIndex = (event: RecordedEvent) => (typeof event.service === 'string' ? managed.indexOf(event.service) : managed.length);
  const tail = events.slice(headCount);
  const network = tail.filter((event) => event.kind === 'bootNetwork');
  const others = tail.filter((event) => event.kind !== 'bootNetwork');
  const sorted = others.map((event, index) => ({ event, index })).sort((a, b) => serviceIndex(a.event) - serviceIndex(b.event) || a.index - b.index).map((item) => item.event);
  // 확인 알림의 시각은 흔들린다
  const cleaned = [...events.slice(0, headCount), ...sorted, ...network].map((event) => {
    if (event.kind === 'status' && event.phase === 'probing') {
      const probe = { ...(event.probe as Record<string, unknown>) };
      delete probe.at;
      return { ...event, probe };
    }
    return event;
  });

  const calls = readCalls();
  const envSets = [...new Set(calls.map((call) => JSON.stringify(call.env)))];
  if (envSets.length > 1) throw new Error(`호출마다 환경이 다릅니다: ${scenario.name}`);
  const workDirs = readdirSync(path.join(root, 'tmp'));
  const overridePath = workDirs[0] ? path.join(root, 'tmp', workDirs[0], 'compose.override.yaml') : '';
  const overrideText = existsSync(overridePath) ? readFileSync(overridePath, 'utf8') : '';

  const expected = {
    ...result,
    events: cleaned,
    calls: normalizeCalls(
      calls.map((call) => call.args),
      managed,
    ),
    env: envSets[0] ? (JSON.parse(envSets[0]) as string[]) : [],
    managed,
    // 실패하거나 취소돼도 샌드박스를 내리지 않는다(Node와 같다): 작업 폴더가 그대로다
    workDirKept: workDirs.length === 1,
    // 포트 충돌 재시도가 미리 정한 포트를 다시 뽑아 override를 다시 썼는지
    overrideRewritten: overrideText !== overrideBefore,
  };
  await sandbox.destroy();
  return expected;
}

const cases = [];
for (const scenario of scenarios) {
  const expected = await run(scenario);
  cases.push({ name: scenario.name, files: scenario.files, services: scenario.services ?? null, readiness: scenario.readiness ?? null, httpStatus: scenario.httpStatus ?? 200, allAnswers: lastAnswers, cancel: scenario.cancel ?? null, ignoreCalls: scenario.ignoreCalls ?? false, expected });
}

server.close();
const file = {
  generatedBy: 'crates/jangseung-server/tests/vectors/gen-sandbox-boot-vectors.ts',
  baseEnv: Object.fromEntries(Object.entries(BASE_ENV).filter(([key]) => !['PATH', 'HOME', 'TMPDIR'].includes(key))),
  cases,
};
writeFileSync(OUT, `${JSON.stringify(file, null, 1)}\n`);
rmSync(root, { recursive: true, force: true });
console.log(`${OUT}: 사례 ${cases.length}개`);
process.exit(0);
