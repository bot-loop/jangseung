import { createHash } from 'node:crypto';
import { chmod, mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { createWorld, git, readDisk, summarizeDocker, type BaselineSnapshot, type Target, type World, type WorldOptions } from './harness';
import { CreateDriver } from './create-scenarios';
import { normalizer } from './normalize';

/**
 * 세션 만들기의 **성공 길**(ADR-263, #1541)을 Node 서버(앞단 + Node)와 Rust 엔진(`--engine rust`, Node 없음)에 같은 요청으로 보내 응답·저장 파일·docker 호출·설정 파일의 글자를 기준 사진으로 고정한다.
 * 거절하는 갈래의 사진(`create-scenarios.ts`)은 세션을 하나도 만들지 않지만 이 사진은 세션을 만든다. 만드는 대상은 **좁은 대상**(작업 복사본·내 폴더 방식 + 기본 계정 + claude-code, 라우트는 늘 지연 기동)뿐이다.
 * 내 폴더 방식(ADR-351)의 세션은 체크포인트 저장소가 세션 폴더의 `.git`이고 작업 트리가 사용자 폴더(프로젝트 폴더)라, 그렇게 읽는다. 지운 세션은 디스크를 읽지 않는다.
 *
 * 사진에는 다음이 든다.
 * - `http`: 만들기 응답(201의 스냅샷)·목록·상세·실패 응답. `events.streams`: 이벤트 되감기.
 * - `disk`: 만든 세션마다 세션 저장 파일(`.git/b-studio/session.json`)·체크포인트 저장소의 모양·샌드박스 작업 폴더의 파일, 홈의 claude 설정 파일(`.claude.json`)의 글자, 세션 저장소와 임시 폴더에 남은 것.
 * - `docker`: 만들 때 부른 호출과 서버가 끝나며 띄운 정리 호출(`atShutdown`).
 *
 * 견주지 않는 것: 살아 있는 세션의 이름 바꾸기·멈추기·지우기(Node는 200, Rust 엔진은 501이다. `crates/jangseung-server/tests/engine_create_run.rs`가 본다),
 * 좁은 대상이 아닌 요청(Node는 만들고 Rust 엔진은 501이다. `create-success-baseline.test.ts`의 Rust 전용 시험이 본다).
 */
export interface CreateSuccessScenario {
  name: string;
  covers: string;
  options?: WorldOptions;
  fixtures?: (world: World) => Promise<void>;
  run: (driver: SuccessDriver) => Promise<void>;
}

/** 안전장치: 이 시험이 쓰는 설정 위치가 모두 임시 세계 안이 아니면 멈춘다(진짜 `~/.claude.json`·`~/.cache/jangseung`·진짜 CLI 설정을 건드리지 않게) */
export function assertWorldIsolated(world: World): void {
  const inside = (place: string | undefined, name: string) => {
    if (place === undefined) return;
    if (path.resolve(place) !== place || !(place === world.root || place.startsWith(`${world.root}${path.sep}`))) throw new Error(`${name}가 임시 세계 밖입니다: ${place}`);
  };
  for (const name of ['HOME', 'TMPDIR', 'JANGSEUNG_SESSIONS_DIR', 'JANGSEUNG_PROJECTS_DIR', 'JANGSEUNG_MODEL_DEFAULTS_FILE', 'JANGSEUNG_LOCAL_TOKEN_FILE', 'JANGSEUNG_AGENT_GATEWAY_DIR']) inside(world.env[name], name);
  // 이 둘은 세계가 정하지 않는다: 있으면 진짜 claude 설정 위치를 가리킬 수 있어 쓰지 않는다
  for (const name of ['CLAUDE_CONFIG_DIR', 'JANGSEUNG_CLAUDE_CONFIG_DIR', 'JANGSEUNG_PROJECTS_STATE_DIR']) {
    if (world.env[name] !== undefined) inside(world.env[name], name);
  }
  if (!world.env.PATH?.startsWith(world.binDir)) throw new Error('PATH의 맨 앞이 가짜 bin이 아닙니다(진짜 claude·docker를 부를 수 있습니다)');
  if (!world.root.startsWith('/tmp/') && !world.root.startsWith('/private/tmp/')) throw new Error(`임시 세계가 /tmp 아래가 아닙니다: ${world.root}`);
}

/** 가짜 `claude`를 로그인 안 됨으로 바꾸거나 되돌린다. 바꾸는 쪽은 `auth status`만 답하는 셸 스크립트다 */
export async function setClaudeLoggedIn(world: World, loggedIn: boolean): Promise<void> {
  const file = path.join(world.binDir, 'claude');
  if (loggedIn) {
    await writeFile(file, `#!/bin/sh\nexec "${process.execPath}" "${path.join(import.meta.dirname, 'fake-claude-terminal.mjs')}" "${path.join(world.binDir, 'claude-terminal.jsonl')}" "$@"\n`);
  } else {
    await writeFile(file, `#!/bin/sh\necho '{"loggedIn":false}'\n`);
  }
  await chmod(file, 0o755);
}

export class SuccessDriver extends CreateDriver {
  /** 만든 세션들: 별명(사진에 남는 이름) → id */
  readonly sessions = new Map<string, string>();
  /** 내 폴더 방식으로 만든 세션의 별명(`workspace: 'local'`) */
  readonly locals = new Set<string>();
  /** 지운 세션의 별명(디스크를 읽지 않는다) */
  readonly deleted = new Set<string>();

  /** 만들기를 보내고 201이면 세션 id를 별명으로 기억한다 */
  async create(step: string, alias: string, body: Record<string, unknown>): Promise<string | undefined> {
    await this.post(step, { projectId: this.world.projectId, ...body });
    const last = this.exchanges.at(-1)!;
    if (last.status !== 201) return undefined;
    const { id, workspace } = last.body as { id: string; workspace?: string };
    this.sessions.set(alias, id);
    if (workspace === 'local') this.locals.add(alias);
    return id;
  }

  /** 값 하나를 그대로 사진에 남긴다(프로세스 밖에서 읽은 값: 설정 파일의 글자 등) */
  observe(step: string, name: string, value: unknown): void {
    this.exchanges.push({ step, method: 'OBSERVE', path: name, status: 0, contentType: null, body: value });
  }

  /** 세션 저장소와 임시 폴더에 남은 것을 사진에 남긴다(세션 폴더 이름은 별명으로 바꾼다) */
  async observeWorld(step: string): Promise<void> {
    const n = normalizer(this.world, '\u0000none', this.#aliases());
    const sessions = (await readdir(this.world.sessionsDir).catch(() => [] as string[])).map((name) => n.text(name)).sort();
    const sandboxWorkDirs = (await readdir(path.join(this.world.root, 'tmp')).catch(() => [] as string[])).filter((name) => name.startsWith('b-studio-')).length;
    const mutating = summarizeDocker(await this.world.dockerCalls(), n).mutating.length;
    this.exchanges.push({ step, method: 'OBSERVE', path: 'world', status: 0, contentType: null, body: { sessions, sandboxWorkDirs, mutatingDockerCalls: mutating } });
  }

  #aliases(): Record<string, string> {
    return Object.fromEntries([...this.sessions].map(([alias, id]) => [id, `<${alias}>`]));
  }

  aliases(): Record<string, string> {
    return this.#aliases();
  }
}

const hash8 = (text: string) => createHash('sha256').update(text).digest('hex').slice(0, 8);

/** 파일 하나를 읽는다(없으면 null). 글자 그대로 남기려고 정규화는 부르는 쪽이 한다 */
async function readText(file: string): Promise<string | null> {
  return readFile(file, 'utf8').catch(() => null);
}

/** 샌드박스 작업 폴더(임시 폴더 아래 `b-studio-<6자>`)의 파일: override 파일은 글자의 지문(정규화한 뒤)만 남긴다 */
async function sandboxWorkDirFiles(world: World, n: ReturnType<typeof normalizer>): Promise<Array<{ files: string[]; overrideDigest: string | null }>> {
  const base = path.join(world.root, 'tmp');
  const out: Array<{ files: string[]; overrideDigest: string | null }> = [];
  for (const name of (await readdir(base).catch(() => [] as string[])).filter((entry) => entry.startsWith('b-studio-')).sort()) {
    const files = (await readdir(path.join(base, name)).catch(() => [] as string[])).sort();
    const override = await readText(path.join(base, name, 'compose.override.yaml'));
    const normalized = override === null ? null : n.text(override).replaceAll(/b-studio-[0-9a-z]{6}/g, 'b-studio-<wd>');
    out.push({ files, overrideDigest: normalized === null ? null : hash8(normalized) });
  }
  return out;
}

/** 성공 시나리오 하나를 돌려 기준 사진을 만든다. `startTarget`만 바꾸면 같은 시나리오를 Node 서버와 Rust 엔진에 돌릴 수 있다 */
export async function runCreateSuccessScenario(scenario: CreateSuccessScenario, startTarget: (world: World) => Promise<Target>): Promise<BaselineSnapshot> {
  const world = await createWorld(scenario.options ?? {});
  let target: Target | undefined;
  try {
    assertWorldIsolated(world);
    await scenario.fixtures?.(world);
    target = await startTarget(world);
    const driver = new SuccessDriver(target.origin, world);
    await scenario.run(driver);
    // Node는 처음 저장을 기다리지 않고 응답한다: 비동기 저장이 끝나도록 잠깐 기다린다
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    const beforeShutdown = (await world.dockerCalls()).length;
    // 서버를 끈 뒤에 읽는다: 종료 때 쓰는 것과 띄우는 정리 명령까지 사진에 들어간다
    await target.stop();
    target = undefined;

    const aliases = driver.aliases();
    const n = normalizer(world, '\u0000none', aliases);
    const disks: Record<string, unknown> = {};
    for (const [alias, id] of driver.sessions) {
      if (driver.deleted.has(alias)) continue;
      const home = path.join(world.sessionsDir, `${world.projectId}-${id}`);
      // 내 폴더 방식: 작업 트리는 사용자 폴더, 체크포인트 저장소는 세션 폴더의 .git. 남은 파일은 세션 폴더(.git 밖)에서 센다(없어야 한다)
      const local = driver.locals.has(alias);
      const disk = await readDisk(local ? { workDir: world.projectRoot, stateDir: home } : { workDir: home });
      n.learnShas([...disk.commits.map((commit) => commit.sha), ...disk.refs.map((ref) => ref.sha)]);
      const files = (await readdir(home, { recursive: true }).catch(() => [] as string[])).filter((file) => !file.split(path.sep).includes('.git')).sort();
      disks[`<${alias}>`] = { commits: disk.commits, refs: disk.refs, status: disk.status, files, sessionJson: disk.sessionJson };
    }
    const claudeConfig = await readText(path.join(world.home, '.claude.json'));
    const leftovers = {
      sessions: (await readdir(world.sessionsDir).catch(() => [] as string[])).map((name) => n.text(name)).sort(),
      sandboxWorkDirs: await sandboxWorkDirFiles(world, n),
    };
    const docker = summarizeDocker(await world.dockerCalls(), n, beforeShutdown);
    return {
      http: driver.exchanges.map((exchange) => ({ ...exchange, path: n.text(exchange.path), body: n.value(exchange.body) })),
      events: { streams: n.value(driver.streams) },
      disk: n.value({ sessions: disks, claudeConfig, leftovers }),
      docker,
    };
  } finally {
    await target?.stop();
    await world.cleanup();
  }
}

/** 홈의 claude 설정 파일을 쓴다(폴더 신뢰 기록) */
async function writeClaudeConfig(world: World, text: string): Promise<void> {
  await mkdir(world.home, { recursive: true });
  await writeFile(path.join(world.home, '.claude.json'), text);
}

const trustOf = (projectRoot: string, indent: string | number = 2) => `${JSON.stringify({ numStartups: 3, projects: { [projectRoot]: { allowedTools: [], hasTrustDialogAccepted: true } } }, null, indent)}\n`;

export const createSuccessScenarios: CreateSuccessScenario[] = [
  {
    name: 'create-success-basic',
    covers: '좁은 대상(작업 복사본·기본 계정·claude-code)의 만들기 201: 응답 스냅샷, 만든 뒤의 목록·상세·이벤트 되감기, 세션 저장 파일, 체크포인트 저장소, 샌드박스 작업 폴더의 override 파일, docker 호출(만들 때 읽기 하나, 종료 때 정리)',
    fixtures: async (world) => {
      await writeFile(world.env.JANGSEUNG_MODEL_DEFAULTS_FILE!, JSON.stringify({ 'demo:claude-code': 'remembered-model', 'demo:claude-code:effort': 'high' }));
    },
    run: async (driver) => {
      await driver.get('처음 목록(세션 없음)', '/api/sessions');
      const first = await driver.create('첫 세션 만들기(기억한 모델을 이어받는다)', 'one', {});
      if (!first) throw new Error('첫 세션을 만들지 못했습니다');
      await driver.create('요청의 모델이 기억보다 앞선다', 'two', { model: 'asked-model', backend: 'claude-code', workspace: 'copy' });
      await driver.create('modelId로도 받는다(빈 글자는 모델 없음)', 'three', { modelId: '', accountId: '' });
      await driver.get('목록(최근 것부터)', '/api/sessions');
      await driver.get('프로젝트로 거른 목록', '/api/sessions?projectId=demo&limit=2');
      await driver.get('상세', `/api/sessions/${first}`);
      await driver.stream('이벤트 되감기', `/api/sessions/${first}/events`);
      await driver.observeWorld('만든 뒤 세계');
    },
  },
  {
    name: 'create-success-trust',
    covers: 'claude 폴더 신뢰 기록(ADR-222): 원본을 믿은 기록이 없거나 설정 파일이 없으면 쓰지 않고, 있으면 세션 폴더를 설정 파일의 글자(들여쓰기·키 순서·다른 항목)를 지켜 적는다. 같은 글자로 다시 쓸 수 없는 파일은 쓰지 않고 알림을 낸다',
    run: async (driver) => {
      const { world } = driver;
      const file = path.join(world.home, '.claude.json');
      await driver.create('설정 파일이 없다: 아무것도 쓰지 않는다', 'none', {});
      driver.observe('설정 파일 없음', 'claude.json', await readText(file));
      await writeClaudeConfig(world, `${JSON.stringify({ projects: { '/somewhere/else': { hasTrustDialogAccepted: true } } }, null, 2)}\n`);
      await driver.create('원본을 믿은 기록이 없다: 쓰지 않는다', 'untrusted', {});
      driver.observe('믿은 기록 없음', 'claude.json', await readText(file));
      await writeClaudeConfig(world, trustOf(world.projectRoot, 4));
      await driver.create('원본을 믿었다(들여쓰기 4칸): 세션 폴더를 적는다', 'trusted', {});
      driver.observe('믿은 기록 있음', 'claude.json', await readText(file));
      await writeClaudeConfig(world, trustOf(world.projectRoot, '\t').replace(/\n$/, ''));
      await driver.create('원본을 믿었다(탭, 끝 줄바꿈 없음)', 'tabbed', {});
      driver.observe('탭 들여쓰기', 'claude.json', await readText(file));
      // 원본에만 있는(커밋하지 않은) 훅 설정: 복사본에도 옮겨지므로 원본과 같다(적는다)
      await mkdir(path.join(world.projectRoot, '.claude'), { recursive: true });
      await writeFile(path.join(world.projectRoot, '.claude', 'settings.json'), '{"hooks":{}}\n');
      await writeClaudeConfig(world, trustOf(world.projectRoot));
      await driver.create('원본에만 있는(커밋하지 않은) 훅 설정은 복사본에도 있어 같다: 적는다', 'hooked', {});
      driver.observe('훅 설정이 있어도 적음', 'claude.json', await readText(file));
      // 설정 파일을 같은 글자로 다시 쓸 수 없으면(`1.0`은 다시 쓰면 `1`이 된다) 쓰지 않고 알림을 낸다
      await writeClaudeConfig(world, trustOf(world.projectRoot).replace('"numStartups": 3', '"ratio": 1.0'));
      const refused = await driver.create('다시 쓸 수 없는 설정 파일: 쓰지 않고 알림', 'refused', {});
      driver.observe('다시 쓸 수 없는 설정 파일', 'claude.json', await readText(file));
      if (refused) await driver.stream('알림이 든 이벤트 되감기', `/api/sessions/${refused}/events`);
      await driver.get('목록', '/api/sessions');
      await driver.observeWorld('만든 뒤 세계');
    },
  },
  {
    name: 'create-success-no-terminal',
    covers: '세션 터미널을 열 수 없는 서버(컨테이너 방식인데 실험 기능이 꺼져 있다): 스냅샷의 terminal이 false이고 폴더 신뢰를 적지 않으며, 종료 때 compose down만 부른다(터미널 컨테이너 지우기는 하지 않는다)',
    options: { env: { JANGSEUNG_TERMINAL: 'container' } },
    run: async (driver) => {
      const { world } = driver;
      await writeClaudeConfig(world, trustOf(world.projectRoot));
      const id = await driver.create('터미널을 열 수 없는 서버에서 만들기', 'one', {});
      driver.observe('설정 파일은 그대로', 'claude.json', await readText(path.join(world.home, '.claude.json')));
      if (id) await driver.get('상세', `/api/sessions/${id}`);
      await driver.observeWorld('만든 뒤 세계');
    },
  },
  {
    name: 'create-success-local',
    covers:
      '내 폴더 방식(workspace: local)의 만들기 201(ADR-351): 작업 복사본 없이 사용자 폴더가 작업 폴더이고 체크포인트 저장소·저장 파일은 세션 폴더에 둔다. 폴더 신뢰를 적지 않고 사용자 저장소를 건드리지 않는다. 같은 폴더의 두 번째 내 폴더 세션은 409, 멈춘 뒤에는 다시 만들고, 지우기는 세션 폴더만 지운다',
    run: async (driver) => {
      const { world } = driver;
      const userStatus = () => git(world.projectRoot, ['status', '--porcelain', '--untracked-files=all']);
      await writeClaudeConfig(world, trustOf(world.projectRoot));
      const first = await driver.create('내 폴더 방식 만들기', 'mine', { workspace: 'local' });
      if (!first) throw new Error('내 폴더 방식 세션을 만들지 못했습니다');
      // 내 폴더 방식의 첫 체크포인트는 만들 때 새로 남기는 커밋이라(작업 복사본은 프로젝트의 커밋을 복제한다) sha가 커밋 시각(초)에 달린다.
      // 같은 폴더로 다시 만든 세션과 같은 초에 남기면 두 sha가 같아지고 다른 초면 달라져, 사진의 sha 번호가 기계 속도에 달린다(트러블슈팅 1022).
      // 다시 만들기 전에 다음 초까지 기다려 두 커밋의 시각이 늘 다르게 한다
      const firstSecond = Math.floor(Date.now() / 1000);
      driver.observe('폴더 신뢰를 적지 않는다', 'claude.json', await readText(path.join(world.home, '.claude.json')));
      driver.observe('사용자 저장소는 그대로', 'user-git-status', await userStatus());
      await driver.create('같은 폴더의 두 번째 내 폴더 세션', 'busy', { workspace: 'local' });
      await driver.get('상세', `/api/sessions/${first}`);
      await driver.get('목록', '/api/sessions');
      await driver.stream('이벤트 되감기', `/api/sessions/${first}/events`);
      await driver.request('멈추기', 'DELETE', `/api/sessions/${first}`);
      while (Math.floor(Date.now() / 1000) <= firstSecond) await new Promise((resolve) => setTimeout(resolve, 20));
      const again = await driver.create('멈춘 뒤 같은 폴더로 다시 만들기', 'again', { workspace: 'local' });
      if (!again) throw new Error('멈춘 뒤 내 폴더 방식 세션을 다시 만들지 못했습니다');
      await driver.request('멈춘 세션 지우기', 'POST', `/api/sessions/${first}/delete`);
      driver.deleted.add('mine');
      driver.observe('지운 뒤 사용자 저장소', 'user-git-status', await userStatus());
      await driver.get('목록: 다시 만든 하나', '/api/sessions');
      await driver.observeWorld('끝난 뒤 세계');
    },
  },
  {
    name: 'create-success-failures',
    covers: '만들다 실패한 뒤 되돌림: 로그인 안 됨 409(세션 폴더를 지움), compose 설정을 못 읽음 500(샌드박스 작업 폴더와 세션 폴더를 지움), 위험한 저장소 설정(복제 단계에서 멈춤). 실패 뒤 같은 세계에서 다시 만들면 성공한다',
    run: async (driver) => {
      const { world } = driver;
      await setClaudeLoggedIn(world, false);
      await driver.create('로그인 안 됨', 'x', {});
      await driver.observeWorld('로그인 안 됨 뒤');
      await setClaudeLoggedIn(world, true);

      await world.setDocker({ rules: [{ when: ['compose', 'config'], reply: { exit: 1, stderr: 'config 실패' } }] });
      await driver.create('compose 설정을 못 읽음', 'y', {});
      await driver.observeWorld('compose 설정 실패 뒤');
      await world.setDocker({});

      await git(world.projectRoot, ['config', '--local', 'core.sshCommand', 'ssh -v']);
      await driver.create('위험한 저장소 설정(원본의 core.sshCommand)', 'z', {});
      await driver.observeWorld('위험한 설정 뒤');
      await git(world.projectRoot, ['config', '--local', '--unset', 'core.sshCommand']);

      await driver.create('고친 뒤 다시 만들면 성공한다', 'ok', {});
      await driver.get('목록: 성공한 하나뿐', '/api/sessions');
      await driver.observeWorld('끝난 뒤 세계');
    },
  },
];
