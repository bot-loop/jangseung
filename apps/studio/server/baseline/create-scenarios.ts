import { mkdir, readdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import http from 'node:http';
import path from 'node:path';
import { createWorld, MINIMAL_FILES, readLocalToken, summarizeDocker, type BaselineSnapshot, type Target, type World, type WorldOptions } from './harness';
import { normalizer } from './normalize';
import { ReadDriver } from './read-scenarios';

/**
 * 세션 만들기(`POST /api/sessions`)가 **요청을 거절하는 갈래**의 시나리오(ADR-258, #1525). 같은 요청을 Node 서버(앞단 + Node)와 Rust 엔진(`--engine rust`, Node 없음)에 보내
 * 상태 코드·글·판정 순서를 기준 사진으로 고정한다.
 *
 * 모든 시나리오의 모든 단계는 **세션을 만들지 못하고 끝난다**: 사진에 만들기에 성공하는 요청이 없다(Node는 세션을 만들고 Rust 엔진은 501이라 견줄 수 없다).
 * 성공 길을 지난 요청이 Node의 다음 거절 갈래에서 끝나도록 일부러 없는 프로젝트(`no-such`)를 쓴다: 앞 판정을 지났다는 증거는 404가 오는 것이다.
 * 프로젝트를 찾았는지는 "찾았으면 400(허용하지 않는 백엔드), 못 찾았으면 404"가 되는 직접 고름 요청으로 가른다(프로젝트 찾기가 백엔드 허용 판정보다 앞이라서다).
 *
 * 사진에는 응답과 세션 폴더·프로젝트 폴더·홈을 포함한 **임시 세계 전체**에서 서버를 띄운 뒤 끝날 때까지 바뀐 파일(`disk.changed`), docker 호출이 든다. 둘 다 없어야 한다.
 * 파일 목록은 사진에 싣지 않는다(Node는 시작할 때 자기 상태 파일을 만들어 두 서버의 목록이 다르다).
 */
export interface CreateScenario {
  name: string;
  covers: string;
  options?: WorldOptions;
  fixtures?: (world: World) => Promise<void>;
  run: (driver: CreateDriver) => Promise<void>;
}

const PROXY_SECRET = 'create-baseline-proxy-secret-0123456789abcdef';
const proxyHeaders = (user: string) => ({ 'x-b-studio-proxy-secret': PROXY_SECRET, 'x-forwarded-user': user });

export class CreateDriver extends ReadDriver {
  /** `POST /api/sessions`. 본문이 글이면 원문 그대로, 아니면 JSON으로 보낸다. `undefined`는 본문 없음 */
  async post(step: string, body: unknown, init: { headers?: Record<string, string>; localToken?: boolean } = {}): Promise<void> {
    const text = body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body);
    // `fetch`는 Host 머리를 주소에서 정해 우리가 쓴 값을 버린다. Host를 바꿔 보낼 때만 날것의 HTTP 요청을 쓴다
    if (init.headers && Object.keys(init.headers).some((name) => name.toLowerCase() === 'host')) {
      await this.#postWithHost(step, text, init);
      return;
    }
    await this.request(step, 'POST', '/api/sessions', { ...init, ...(text === undefined ? {} : { body: text }) });
  }

  async #postWithHost(step: string, text: string | undefined, init: { headers?: Record<string, string>; localToken?: boolean }): Promise<void> {
    const token: Record<string, string> = init.localToken === false ? {} : { cookie: `b_studio_local=${await readLocalToken(this.world)}` };
    const url = new URL('/api/sessions', this.origin);
    const headers = { ...(text === undefined ? {} : { 'content-type': 'application/json', 'content-length': String(Buffer.byteLength(text)) }), ...token, ...init.headers };
    const { status, contentType, raw } = await new Promise<{ status: number; contentType: string | null; raw: string }>((resolve, reject) => {
      const request = http.request({ host: url.hostname, port: url.port, path: url.pathname, method: 'POST', headers }, (response) => {
        const chunks: Buffer[] = [];
        response.on('data', (chunk: Buffer) => chunks.push(chunk));
        response.on('end', () => resolve({ status: response.statusCode ?? 0, contentType: response.headers['content-type'] ?? null, raw: Buffer.concat(chunks).toString('utf8') }));
      });
      request.on('error', reject);
      request.end(text);
    });
    let body: unknown = raw;
    try {
      body = raw === '' ? null : JSON.parse(raw);
    } catch {
      // JSON이 아닌 본문은 글 그대로 남긴다
    }
    const scrubbed = JSON.parse(JSON.stringify(body).replaceAll(this.world.root, '<root>')) as unknown;
    this.exchanges.push({ step, method: 'POST', path: '/api/sessions', ...(text === undefined ? {} : { sent: text }), status, contentType, body: scrubbed } as (typeof this.exchanges)[number]);
  }

  /** 프로젝트를 찾았는지 가르는 요청: 직접 고름 + 허용하지 않는 백엔드. 찾았으면 400(허용 목록 밖), 못 찾았으면 404 */
  async probe(step: string, projectId: unknown, init: { headers?: Record<string, string>; localToken?: boolean } = {}): Promise<void> {
    await this.post(step, { projectId, route: 'direct', backend: 'gemini', request: '확인', terminal: true }, init);
  }
}

/** 프로젝트 폴더 하나를 쓴다(git 저장소가 아니어도 `loadProject`는 읽는다) */
export async function writeProject(dir: string, files: Record<string, string> = MINIMAL_FILES): Promise<void> {
  for (const [file, content] of Object.entries(files)) {
    await mkdir(path.dirname(path.join(dir, file)), { recursive: true });
    await writeFile(path.join(dir, file), content);
  }
}

const SPEC_ONLY: Record<string, string> = { 'studio.yaml': MINIMAL_FILES['studio.yaml']! };

/** 임시 세계의 파일 지문(상대 경로 → 해시). 가짜 docker의 기록(`bin`)·앞단의 소켓(`run`)·서버가 시작할 때 만드는 로컬 토큰·`.git`·tsx의 캐시는 뺀다 */
async function worldTree(root: string, dir = root, out: Record<string, string> = {}): Promise<Record<string, string>> {
  for (const entry of await readdir(dir, { withFileTypes: true }).catch(() => [])) {
    const full = path.join(dir, entry.name);
    const relative = path.relative(root, full);
    // `.git`의 객체 이름은 만든 시각으로 달라진다(프로젝트 폴더의 git 저장소)
    // `tmp/tsx-*`는 Node를 띄우는 tsx의 컴파일 캐시다(Node 서버가 일하는 동안 늘어난다)
    if (['bin', 'run', 'local-token'].includes(relative) || entry.name === '.git' || entry.name.startsWith('tsx-')) continue;
    if (entry.isDirectory()) await worldTree(root, full, out);
    else if (entry.isSymbolicLink()) out[relative] = `link:${await readFile(full, 'utf8').catch(() => '→')}`;
    else if (entry.isFile()) out[relative] = createHash('sha256').update(await readFile(full)).digest('hex');
    // 소켓·파이프(tsx가 임시 폴더에 둔다)는 읽지 않고 있다는 사실만 남긴다
    else out[relative] = 'special';
  }
  return out;
}

const TERMINAL: WorldOptions = { terminal: true };

export const createScenarios: CreateScenario[] = [
  {
    name: 'create-body-errors',
    covers: '일반 세션 만들기의 본문 검사: 읽지 못하는 본문은 {}로 보고, projectId·accountId·workspace·terminal·model·backend 형식 검사와 그 순서, 허용 목록 밖 백엔드. 어느 것도 세션을 만들지 않는다',
    run: async (driver) => {
      const post = (step: string, body: unknown) => driver.post(step, body);
      await post('본문 없음', undefined);
      await post('깨진 JSON은 {}로 본다', '{');
      await post('빈 글자', '');
      await post('빈 객체', {});
      await post('배열', '[]');
      await post('숫자', '5');
      await post('글자 하나', '"demo"');
      await post('참', 'true');
      await post('BOM이 앞에 붙은 본문은 읽는다', '﻿{"projectId":"no-such"}');
      await post('projectId가 숫자', { projectId: 5 });
      await post('projectId가 null', { projectId: null });
      await post('projectId가 객체', { projectId: { id: 'demo' } });
      await post('같은 키가 둘이면 뒤가 이긴다', '{"projectId":5,"projectId":"no-such"}');
      await post('accountId가 숫자', { projectId: 'no-such', accountId: 5 });
      await post('accountId가 null', { projectId: 'no-such', accountId: null });
      await post('workspace가 모르는 글자', { projectId: 'no-such', workspace: 'remote' });
      await post('workspace가 숫자', { projectId: 'no-such', workspace: 5 });
      await post('workspace가 false', { projectId: 'no-such', workspace: false });
      await post('workspace가 null이면 copy다(프로젝트 404까지 간다)', { projectId: 'no-such', workspace: null });
      await post('workspace가 copy', { projectId: 'no-such', workspace: 'copy' });
      await post('workspace가 local(인증을 끈 개인 PC라 프로젝트 404까지 간다)', { projectId: 'no-such', workspace: 'local' });
      await post('accountId가 workspace보다 앞이다', { projectId: 'no-such', accountId: 5, workspace: 'remote' });
      await post('projectId가 accountId보다 앞이다', { accountId: 5, workspace: 'remote' });
      await post('terminal만 보내면(route 없음)', { projectId: 'no-such', terminal: false });
      await post('terminal이 null이어도 거절', { projectId: 'no-such', terminal: null });
      await post('terminal이 글자', { projectId: 'no-such', terminal: 'yes' });
      await post('model이 숫자', { projectId: 'no-such', model: 5 });
      await post('modelId가 숫자', { projectId: 'no-such', modelId: 5 });
      await post('model이 null이고 modelId가 숫자', { projectId: 'no-such', model: null, modelId: 5 });
      await post('model과 modelId가 모두 null', { projectId: 'no-such', model: null, modelId: null });
      await post('model만 null이면 통과(프로젝트 404까지 간다)', { projectId: 'no-such', model: null });
      await post('model이 글자면 modelId는 보지 않는다', { projectId: 'no-such', model: 'sonnet', modelId: 5 });
      await post('model이 앞선다: model이 숫자면 modelId가 글자여도 거절', { projectId: 'no-such', model: 5, modelId: 'sonnet' });
      await post('backend가 숫자', { projectId: 'no-such', backend: 5 });
      await post('backend가 null', { projectId: 'no-such', backend: null });
      await post('허용 목록 밖 백엔드', { projectId: 'no-such', backend: 'gemini' });
      await post('모르는 백엔드', { projectId: 'no-such', backend: 'kontainer' });
      await post('demo는 서버 모드가 아니라 거절', { projectId: 'no-such', backend: 'demo' });
      await post('빈 backend는 서버 모드(프로젝트 404까지 간다)', { projectId: 'no-such', backend: '' });
      await post('서버 모드와 같은 backend(프로젝트 404까지 간다)', { projectId: 'no-such', backend: 'claude-code' });
      await post('model 검사가 backend 검사보다 앞이다', { projectId: 'no-such', model: 5, backend: 5 });
      await post('백엔드 거절이 계정 거절보다 앞이다', { projectId: 'no-such', backend: 'gemini', accountId: 'nope' });
      await post('모르는 키는 무시한다(프로젝트 404까지 간다)', { projectId: 'no-such', extra: [1, 2], request: 3, intent: 'plan', allowCheckChanges: 'yes' });
    },
  },
  {
    name: 'create-backends-env',
    covers: 'JANGSEUNG_BACKENDS가 허용 목록을 넓힌다: 서버 모드가 먼저, 공백·빈 항목·겹침은 정리하고 거절 글에 그 순서로 싣는다. 허용한 백엔드는 다음 판정(프로젝트 404)까지 간다',
    options: { env: { JANGSEUNG_BACKENDS: ' codex ,, gemini,codex, claude-code' } },
    run: async (driver) => {
      await driver.post('허용 목록 밖 백엔드(글에 허용 목록)', { projectId: 'no-such', backend: 'api' });
      await driver.post('허용한 codex(프로젝트 404까지 간다)', { projectId: 'no-such', backend: 'codex' });
      await driver.post('허용한 gemini', { projectId: 'no-such', backend: 'gemini' });
      await driver.post('서버 모드', { projectId: 'no-such', backend: 'claude-code' });
      await driver.post('demo는 거절', { projectId: 'no-such', backend: 'demo' });
      await driver.post('대소문자가 다르면 거절', { projectId: 'no-such', backend: 'Codex' });
      await driver.post('앞뒤 공백이 있으면 거절', { projectId: 'no-such', backend: ' codex' });
    },
  },
  {
    name: 'create-accounts',
    covers: '계정 확인: 목록에 없으면 400, 다른 CLI의 계정이면 400(이름·CLI·고른 AI), 기본 계정(파일에 없어도)·이름을 붙인 기본 계정·더한 계정, 꼴이 틀린 id, 빈 id는 무시. 계정 확인은 프로젝트 404보다 앞이다',
    options: { env: { JANGSEUNG_BACKENDS: 'codex' } },
    fixtures: async (world) => {
      const file = path.join(world.home, '.config', 'jangseung', 'accounts.json');
      await mkdir(path.dirname(file), { recursive: true });
      await writeFile(
        file,
        JSON.stringify({
          accounts: [
            { id: 'acct-11111111', name: '업무 "A"', backend: 'codex', configDir: path.join(world.home, '.codex-work') },
            { id: 'acct-22222222', name: '개인', backend: 'claude-code', configDir: path.join(world.home, '.claude-me') },
            { id: 'claude-code', name: '내 Claude', backend: 'claude-code' },
          ],
        }),
      );
    },
    run: async (driver) => {
      const post = (step: string, accountId: unknown, backend?: string) => driver.post(step, { projectId: 'no-such', accountId, ...(backend === undefined ? {} : { backend }) });
      await post('codex 계정을 codex로(프로젝트 404까지 간다)', 'acct-11111111', 'codex');
      await post('codex 계정을 서버 모드(claude-code)로: 다른 CLI', 'acct-11111111');
      await post('claude-code 계정을 codex로: 다른 CLI', 'acct-22222222', 'codex');
      await post('claude-code 계정을 claude-code로', 'acct-22222222', 'claude-code');
      await post('이름을 붙인 기본 계정을 claude-code로', 'claude-code');
      await post('이름을 붙인 기본 계정을 codex로: 글에 붙인 이름', 'claude-code', 'codex');
      await post('파일에 없는 기본 계정 codex를 codex로', 'codex', 'codex');
      await post('파일에 없는 기본 계정 codex를 claude-code로: 글에 기본', 'codex');
      await post('기본 계정 gemini(허용하지 않는 백엔드지만 계정은 있다)를 claude-code로', 'gemini');
      await post('목록에 없는 계정', 'acct-99999999');
      await post('꼴이 틀린 id(공백·대문자)', 'Bad ID');
      await post('꼴이 틀린 id(41자)', `a${'b'.repeat(40)}`);
      await post('꼴이 맞는 id(40자)는 목록에 없을 뿐', `a${'b'.repeat(39)}`);
      await post('글에 싣는 id: 따옴표·역슬래시·제어 글자', '"\\\u0001\u007f');
      await post('글에 싣는 id: 한글과 이모지', '계정😀');
      await post('빈 id는 넘기지 않은 것과 같다(프로젝트 404까지 간다)', '');
      await post('null이면 거절', null);
      await driver.post('계정 거절이 프로젝트 404보다 앞이다(찾는 프로젝트가 없어도)', { projectId: 'no-such', accountId: 'acct-99999999' });
      await driver.post('규칙으로 고르는 요청에서는 프로젝트가 먼저다(계정은 AI 로그인 확인 때 본다)', { projectId: 'no-such', route: 'direct', backend: 'codex', accountId: 'acct-99999999', request: 'x', terminal: true });
    },
  },
  {
    name: 'create-project-lookup',
    covers: '프로젝트 찾기: 예제 폴더(studio.yaml과 compose 파일이 읽히는 폴더만), 링크·파일·대소문자가 다른 이름·읽히지 않는 설정은 404, 등록부의 폴더(같은 id가 겹치면 첫 항목, 읽히지 않으면 404), id의 꼴 검사(경로를 가리키는 글자)',
    options: TERMINAL,
    fixtures: async (world) => {
      const { projectsDir, root } = world;
      await writeProject(path.join(projectsDir, 'valid-two'));
      await mkdir(path.join(projectsDir, 'noyaml'), { recursive: true });
      await writeFile(path.join(projectsDir, 'noyaml', 'readme.txt'), '프로젝트가 아니다\n');
      await writeProject(path.join(projectsDir, 'broken'), { ...MINIMAL_FILES, 'studio.yaml': 'version: 1\nname: [\n' });
      await writeProject(path.join(projectsDir, 'badshape'), { ...MINIMAL_FILES, 'studio.yaml': 'version: 2\n' });
      await writeProject(path.join(projectsDir, 'nocompose'), SPEC_ONLY);
      await writeProject(path.join(projectsDir, 'Mixed'));
      await writeFile(path.join(projectsDir, 'afile'), '폴더가 아니다\n');
      await symlink(path.join(projectsDir, 'valid-two'), path.join(projectsDir, 'linked'));
      // 등록부
      const registered = path.join(root, 'registered');
      await writeProject(path.join(registered, 'good'));
      await writeProject(path.join(registered, 'bad'), { ...MINIMAL_FILES, 'studio.yaml': 'version: 1\nname: [\n' });
      await mkdir(path.join(registered, 'empty'), { recursive: true });
      const registry = path.join(root, 'projects.json');
      await writeFile(
        registry,
        JSON.stringify({
          projects: [
            { id: 'reg-good', path: path.join(registered, 'good'), addedAt: '2026-01-01T00:00:00.000Z' },
            { id: 'reg-bad', path: path.join(registered, 'bad') },
            { id: 'reg-empty', path: path.join(registered, 'empty') },
            { id: 'reg-missing', path: path.join(registered, 'nowhere') },
            // 같은 id가 둘이면 첫 항목이 쓰인다(첫 항목은 읽히지 않는다)
            { id: 'reg-dup-bad-first', path: path.join(registered, 'bad') },
            { id: 'reg-dup-bad-first', path: path.join(registered, 'good') },
            { id: 'reg-dup-good-first', path: path.join(registered, 'good') },
            { id: 'reg-dup-good-first', path: path.join(registered, 'bad') },
            // 예제 폴더가 프로젝트가 아니면(studio.yaml 없음) 같은 id의 등록부 항목이 쓰인다
            { id: 'noyaml', path: path.join(registered, 'good') },
            // 예제 폴더에 읽히지 않는 설정이 있으면 같은 id의 등록부 항목은 건너뛴다
            { id: 'broken', path: path.join(registered, 'good') },
            // 링크인 폴더는 예제 폴더가 아니라서 같은 id의 등록부 항목이 쓰인다
            { id: 'linked', path: path.join(registered, 'good') },
            // 꼴이 틀린 항목은 버린다
            { id: 'Reg-Upper', path: path.join(registered, 'good') },
            { id: 'reg-nopath' },
            { id: 5, path: path.join(registered, 'good') },
            null,
            'reg-good',
          ],
        }),
      );
      world.env.JANGSEUNG_PROJECT_REGISTRY = registry;
    },
    run: async (driver) => {
      // 찾았으면 400(백엔드 허용 판정까지 갔다), 못 찾았으면 404
      await driver.probe('기본 프로젝트(demo)', 'demo');
      await driver.probe('예제 폴더의 다른 프로젝트', 'valid-two');
      await driver.probe('없는 프로젝트', 'no-such');
      await driver.probe('studio.yaml이 없는 폴더', 'noyaml');
      await driver.probe('문법이 틀린 studio.yaml', 'broken');
      await driver.probe('스키마가 틀린 studio.yaml', 'badshape');
      await driver.probe('compose 파일이 없는 폴더(목록에 들지 않는다)', 'nocompose');
      await driver.probe('폴더 이름의 대소문자가 id와 다르다', 'mixed');
      await driver.probe('대문자 id', 'Mixed');
      await driver.probe('링크인 폴더', 'linked');
      await driver.probe('파일', 'afile');
      await driver.probe('등록부의 프로젝트', 'reg-good');
      await driver.probe('등록부의 읽히지 않는 프로젝트', 'reg-bad');
      await driver.probe('등록부의 빈 폴더', 'reg-empty');
      await driver.probe('등록부의 없는 폴더', 'reg-missing');
      await driver.probe('같은 id가 둘이고 첫 항목이 읽히지 않는다', 'reg-dup-bad-first');
      await driver.probe('같은 id가 둘이고 첫 항목이 읽힌다', 'reg-dup-good-first');
      await driver.probe('예제 폴더가 프로젝트가 아니면 등록부가 쓰인다', 'noyaml');
      await driver.probe('예제 폴더에 읽히지 않는 설정이 있으면 등록부도 건너뛴다', 'broken');
      await driver.probe('링크인 예제 폴더 대신 등록부가 쓰인다', 'linked');
      await driver.probe('꼴이 틀린 등록부 항목(대문자 id)', 'Reg-Upper');
      await driver.probe('꼴이 틀린 등록부 항목(경로 없음)', 'reg-nopath');
      // id의 꼴: 경로를 가리킬 수 있는 글자는 폴더를 찾기 전에 거절한다(404)
      for (const id of ['../valid-two', 'valid-two/', '/valid-two', './valid-two', 'valid-two/..', '..', '.', '', ' ', 'valid-two ', ' valid-two', 'VALID-TWO', '-valid', 'valid\ntwo', 'valid-two\n', 'valid\u0000two', '%76alid-two', 'valid%2Ftwo', 'valid\\two', '가', 'valid-two​', 'ｖalid-two', '/tmp/projects/valid-two', '~', 'valid-two#', 'valid-two?x=1']) {
        await driver.probe(`id 꼴: ${JSON.stringify(id)}`, id);
      }
      await driver.probe('id가 숫자', 5);
      await driver.post('일반 세션 만들기도 같은 404(없는 프로젝트)', { projectId: 'no-such' });
      await driver.post('일반 세션 만들기: 경로를 가리키는 id', { projectId: '../valid-two' });
      await driver.post('일반 세션 만들기: 읽히지 않는 프로젝트', { projectId: 'broken' });
    },
  },
  {
    name: 'create-routed-errors',
    covers: '규칙·직접 고름(route)의 검사 순서: route·backend·model·modelId·request·intent·terminal·allowCheckChanges 형식, route 없이 terminal 없음, 없는 프로젝트 404, 허용 목록 밖 백엔드 400(프로젝트를 찾은 뒤)',
    options: TERMINAL,
    run: async (driver) => {
      const post = (step: string, body: Record<string, unknown>) => driver.post(step, { projectId: 'demo', route: 'direct', backend: 'claude-code', request: '버튼을 만들어 주세요', terminal: true, ...body });
      await post('route가 모르는 글자', { route: 'random' });
      await post('route가 null', { route: null });
      await post('route가 숫자', { route: 5 });
      await post('규칙과 backend를 함께', { route: 'rules', backend: 'claude-code' });
      await post('규칙과 model을 함께', { route: 'rules', backend: undefined, model: 'sonnet' });
      await post('규칙과 modelId를 함께', { route: 'rules', backend: undefined, modelId: 'sonnet' });
      await post('규칙과 accountId를 함께', { route: 'rules', backend: undefined, accountId: 'claude-code' });
      await post('규칙과 model:null도 함께로 센다', { route: 'rules', backend: undefined, model: null });
      await post('직접 고르는데 backend 없음', { backend: undefined });
      await post('직접 고르는데 backend가 빈 글자', { backend: '' });
      await post('직접 고르는데 backend가 숫자', { backend: 5 });
      await post('직접 고르는데 model이 숫자', { model: 5 });
      await post('직접 고르는데 model이 null', { model: null });
      await post('직접 고르는데 modelId를 보냄', { modelId: 'sonnet' });
      await post('request가 없음', { request: undefined });
      await post('request가 빈 글자', { request: '' });
      await post('request가 공백뿐', { request: ' \t\n  ﻿' });
      await post('request가 숫자', { request: 5 });
      await post('intent가 모르는 글자', { intent: 'plan' });
      await post('intent가 숫자', { intent: 5 });
      await post('terminal이 false', { terminal: false });
      await post('terminal이 null', { terminal: null });
      await post('terminal이 글자', { terminal: 'true' });
      await post('allowCheckChanges가 글자', { allowCheckChanges: 'yes' });
      await post('allowCheckChanges가 null', { allowCheckChanges: null });
      await post('allowCheckChanges가 숫자', { allowCheckChanges: 1 });
      await post('terminal이 없음(route는 터미널로만 보낸다)', { terminal: undefined });
      await post('terminal이 없고 allowCheckChanges도 틀림: 형식이 앞이다', { terminal: undefined, allowCheckChanges: 'yes' });
      await post('request 검사가 intent 검사보다 앞이다', { request: '', intent: 'plan' });
      await post('projectId 검사가 route 검사보다 앞이다(projectId가 숫자)', { projectId: 5, route: 'random' });
      await post('projectId가 숫자', { projectId: 5 });
      await post('accountId가 숫자', { accountId: 5 });
      await post('workspace가 틀림', { workspace: 'remote' });
      // 형식이 맞으면 프로젝트 → 백엔드 허용 순서
      await post('없는 프로젝트(직접)', { projectId: 'no-such' });
      await post('없는 프로젝트(규칙)', { projectId: 'no-such', route: 'rules', backend: undefined });
      await post('없는 프로젝트와 허용하지 않는 백엔드: 프로젝트가 앞이다', { projectId: 'no-such', backend: 'gemini' });
      await post('찾은 프로젝트 + 허용 목록 밖 백엔드', { backend: 'gemini' });
      await post('찾은 프로젝트 + 모르는 백엔드', { backend: 'nope' });
      await post('찾은 프로젝트 + demo', { backend: 'demo' });
      await post('찾은 프로젝트 + 대소문자가 다른 백엔드', { backend: 'Claude-Code' });
      await post('찾은 프로젝트 + 앞뒤 공백이 있는 백엔드', { backend: ' claude-code' });
      await post('글에 싣는 백엔드: 따옴표·역슬래시·제어 글자', { backend: '"\\\u0001' });
      await post('글에 싣는 백엔드: 한글과 이모지', { backend: '백엔드😀' });
      await driver.post('route도 없고 terminal만 true', { projectId: 'demo', terminal: true });
    },
  },
  {
    name: 'create-routed-terminal-reasons',
    covers: '직접 고른 AI를 터미널로 띄울 수 없는 까닭(실험 기능이 꺼진 상태의 Gemini·OpenCode·Command Code, 터미널로 띄울 수 없는 AI): 프로젝트를 찾은 뒤 400과 까닭 글',
    options: { env: { JANGSEUNG_BACKENDS: 'gemini,opencode,commandcode,codex' } },
    run: async (driver) => {
      const post = (step: string, backend: string) => driver.post(step, { projectId: 'demo', route: 'direct', backend, request: '확인', terminal: true });
      await post('Gemini는 실험 기능이 필요하다', 'gemini');
      await post('OpenCode는 실험 기능이 필요하다', 'opencode');
      await post('Command Code는 실험 기능이 필요하다', 'commandcode');
      await post('허용 목록 밖: demo', 'demo');
      await post('허용 목록 밖: api', 'api');
      await driver.post('없는 프로젝트가 먼저다', { projectId: 'no-such', route: 'direct', backend: 'gemini', request: '확인', terminal: true });
    },
  },
  {
    name: 'create-terminal-access',
    covers: '터미널 접근(terminal: true): 이 컴퓨터의 주소가 아니면 403(앞단이 허용한 이름이어도), 터미널을 쓸 수 없는 서버(컨테이너 방식은 실험 기능 필요, 방식 글자가 틀림)는 route 검사 뒤 400. 접근 검사는 본문 검사(projectId)보다 앞이다',
    options: { env: { JANGSEUNG_ALLOWED_HOSTS: 'remote.test', JANGSEUNG_TERMINAL: 'container' } },
    run: async (driver) => {
      const remote = { headers: { host: 'remote.test' } };
      await driver.post('허용한 다른 이름으로 온 터미널 요청: 403(본문이 틀려도 접근이 앞이다)', { terminal: true }, remote);
      await driver.post('허용한 다른 이름으로 온 터미널 요청(올바른 본문): 403', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: 'x', terminal: true }, remote);
      await driver.post('허용한 다른 이름이어도 터미널이 아니면 접근 검사를 하지 않는다(본문 400)', {}, remote);
      await driver.post('이 컴퓨터 주소의 터미널 요청: 본문 검사로 간다', { terminal: true });
      await driver.post('컨테이너 방식인데 실험 기능이 꺼져 있다: route 형식이 맞으면 400', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: 'x', terminal: true });
      await driver.post('형식 검사가 터미널을 쓸 수 있는지보다 앞이다', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: '', terminal: true });
      await driver.post('터미널을 쓸 수 있는지가 프로젝트 찾기보다 앞이다', { projectId: 'no-such', route: 'direct', backend: 'claude-code', request: 'x', terminal: true });
      await driver.post('route는 있고 terminal이 없다', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: 'x' });
    },
  },
  {
    name: 'create-terminal-typo',
    covers: 'JANGSEUNG_TERMINAL의 글자가 틀리면 터미널을 쓸 수 없는 서버로 닫는다: 이 컴퓨터 주소의 터미널 요청은 접근 검사를 지나 route 검사 뒤 400',
    options: { env: { JANGSEUNG_TERMINAL: 'kontainer', JANGSEUNG_EXPERIMENTAL: '1' } },
    run: async (driver) => {
      await driver.post('글자가 틀린 방식에서 터미널 요청', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: 'x', terminal: true });
      await driver.post('일반 세션 만들기는 터미널 방식을 보지 않는다(프로젝트 404)', { projectId: 'no-such' });
    },
  },
  {
    name: 'create-proxy-auth',
    covers: '인증(프록시)을 켠 서버: 사용자를 확인한 요청만, 내 폴더(local)는 403(프로젝트 404보다 앞), 서버 방식 터미널이 꺼져 있으면 터미널 요청은 이 컴퓨터 주소가 아닐 때 403·맞을 때 400(까닭 글), 터미널이 아닌 요청은 주소를 보지 않는다',
    options: { env: { JANGSEUNG_AUTH: 'proxy', JANGSEUNG_AUTH_PROXY_SECRET: PROXY_SECRET, JANGSEUNG_AUTH_ADMINS: 'root' } },
    run: async (driver) => {
      const as = (user: string, extra: Record<string, string> = {}) => ({ headers: { ...proxyHeaders(user), ...extra }, localToken: false });
      await driver.post('서명 없는 요청은 앞단이 거절한다(401)', { projectId: 'no-such' }, { localToken: false });
      await driver.post('일반 만들기(프로젝트 404까지 간다)', { projectId: 'no-such' }, as('dev'));
      await driver.post('내 폴더(local)는 403이고 프로젝트 404보다 앞이다', { projectId: 'no-such', workspace: 'local' }, as('dev'));
      await driver.post('내 폴더와 틀린 backend: 백엔드가 앞이다', { projectId: 'no-such', workspace: 'local', backend: 'gemini' }, as('dev'));
      await driver.post('다른 주소에서 온 일반 요청은 주소를 보지 않는다', { projectId: 'no-such' }, as('dev', { host: 'cloud.example' }));
      await driver.post('다른 주소에서 온 터미널 요청: 서버 방식 터미널이 꺼져 있어 403(까닭 글)', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: 'x', terminal: true }, as('dev', { host: 'cloud.example' }));
      await driver.post('다른 주소에서 온 터미널 요청은 본문 검사보다 앞에서 403', { terminal: true }, as('dev', { host: 'cloud.example' }));
      await driver.post('이 컴퓨터 주소의 터미널 요청: 접근을 지나 route 검사', { terminal: true }, as('dev'));
      await driver.post('이 컴퓨터 주소의 터미널 요청: 터미널을 쓸 수 없는 서버라 400(까닭 글)', { projectId: 'demo', route: 'direct', backend: 'claude-code', request: 'x', terminal: true }, as('dev'));
    },
  },
  {
    name: 'create-config-token-limit',
    covers: 'JANGSEUNG_SESSION_TOKEN_LIMIT가 양의 정수가 아니면 500(계정·백엔드 검사 뒤, 프로젝트 404 앞): 만들기 전에 거절한다',
    options: { env: { JANGSEUNG_SESSION_TOKEN_LIMIT: ' 0_0 ' } },
    run: async (driver) => {
      await driver.post('한도 설정이 틀림(프로젝트가 없어도 500)', { projectId: 'no-such' });
      await driver.post('백엔드 거절이 설정 거절보다 앞이다', { projectId: 'no-such', backend: 'gemini' });
      await driver.post('본문 거절이 설정 거절보다 앞이다', {});
    },
  },
  {
    name: 'create-rules-file-refused',
    covers:
      '규칙 파일을 쓸 수 없으면(깨진 JSON·형식 오류·허용하지 않는 백엔드·읽지 못하는 자리) 규칙으로 고르는 만들기를 409로 거절한다(#1866): 무엇이 틀렸는지 싣고 서버 경로·모르는 이름은 싣지 않는다. 고친 파일은 다시 읽는다. 프로젝트 404가 앞이고, 직접 고르기는 규칙 파일을 보지 않는다',
    options: TERMINAL,
    // 규칙 파일을 단계마다 바꾸므로 사진의 "바뀐 파일"에서 빠지는 bin 폴더에 둔다(기본 자리 찾기는 기준 사진 desk-rules-broken-then-fixed와 Rust 시험이 본다)
    fixtures: async (world) => {
      world.env.JANGSEUNG_BACKEND_RULES_FILE = path.join(world.binDir, 'backend-rules.json');
      await writeFile(world.env.JANGSEUNG_BACKEND_RULES_FILE, '{"rules":[');
    },
    run: async (driver) => {
      const file = driver.world.env.JANGSEUNG_BACKEND_RULES_FILE!;
      const rules = (step: string, body: Record<string, unknown> = {}) => driver.post(step, { projectId: 'demo', route: 'rules', request: '버튼을 만들어 주세요', terminal: true, ...body });
      await rules('깨진 JSON');
      await rules('깨진 JSON(내 폴더 방식)', { workspace: 'local' });
      await rules('깨진 JSON(질문)', { intent: 'ask' });
      await rules('없는 프로젝트가 앞이다', { projectId: 'no-such' });
      await driver.post('직접 고르기는 규칙 파일을 보지 않는다(허용 목록 밖 400)', { projectId: 'demo', route: 'direct', backend: 'gemini', request: '확인', terminal: true });
      await writeFile(file, JSON.stringify({ rules: [{ backend: 'claude-code' }, { when: { risk: 'low' }, backend: 'claude-code' }] }));
      await rules('고친 파일을 다시 읽는다: 형식이 틀린 규칙');
      await writeFile(file, JSON.stringify({ rules: [{ backend: 'claude-code' }], fallback: { backend: 'gemini' } }));
      await rules('허용 목록에 없는 백엔드(이름을 싣는다)');
      await writeFile(file, JSON.stringify({ rules: [{ backend: '/home/me/secret-notes' }] }));
      await rules('모르는 이름의 백엔드(이름을 싣지 않는다)');
      await rm(file);
      await mkdir(file);
      await rules('읽지 못하는 자리(폴더)');
    },
  },
  {
    name: 'create-config-preview',
    covers: 'JANGSEUNG_PREVIEW_DOMAIN을 정했는데 호스트 이름이나 포트가 틀리면 500(토큰 한도 검사 뒤, 내 폴더 403·프로젝트 404 앞)',
    options: { env: { JANGSEUNG_PREVIEW_DOMAIN: ' Preview ', JANGSEUNG_PREVIEW_PORT: '70000' } },
    run: async (driver) => {
      await driver.post('미리보기 설정이 틀림(프로젝트가 없어도 500)', { projectId: 'no-such' });
      await driver.post('내 폴더 검사보다 앞이다', { projectId: 'no-such', workspace: 'local' });
      await driver.post('계정 거절이 앞이다', { projectId: 'no-such', accountId: 'nope' });
    },
  },
];

/**
 * 만들기 거절 시나리오 하나를 돌려 기준 사진을 만든다. 서버를 띄운 뒤 끝날 때까지 임시 세계(세션 폴더·프로젝트·홈) 전체에서 바뀐 파일이 없어야 하고 docker를 부르지 않아야 한다.
 * `startTarget`만 바꾸면 같은 시나리오를 Node 서버와 Rust 엔진에 돌릴 수 있다
 */
export async function runCreateScenario(scenario: CreateScenario, startTarget: (world: World) => Promise<Target>): Promise<BaselineSnapshot> {
  const world = await createWorld(scenario.options ?? {});
  let target: Target | undefined;
  try {
    await scenario.fixtures?.(world);
    target = await startTarget(world);
    const before = await worldTree(world.root);
    const driver = new CreateDriver(target.origin, world);
    await scenario.run(driver);
    await target.stop();
    target = undefined;
    const after = await worldTree(world.root);
    const changed = Object.keys({ ...before, ...after })
      .filter((file) => before[file] !== after[file])
      .sort();
    const n = normalizer(world, '\u0000none', {});
    return {
      http: driver.exchanges,
      events: { streams: driver.streams },
      disk: { changed },
      docker: summarizeDocker(await world.dockerCalls(), n),
    };
  } finally {
    await target?.stop();
    await world.cleanup();
  }
}
