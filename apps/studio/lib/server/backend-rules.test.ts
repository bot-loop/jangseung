import { mkdir, mkdtemp, readFile, rename, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { StudioError } from './errors';
import { chooseBackend, chooseDirect, previewBackend, readBackendRules, resetBackendRulesCache, saveBackendRules, type RoutingDeps } from './backend-rules';

/**
 * 규칙 저장과 고르기(#822). 로그인 확인은 가짜(deps.ready)로 바꾼다 — 실제 CLI를 띄우지 않는다.
 */
let file: string;
const saved = process.env.JANGSEUNG_BACKEND_RULES_FILE;

function deps(notReady: Record<string, string> = {}): RoutingDeps & { checked: string[] } {
  const checked: string[] = [];
  return {
    checked,
    allowed: () => ['claude-code', 'codex', 'commandcode'],
    defaultBackend: () => 'claude-code',
    async ready(backend) {
      checked.push(backend);
      if (notReady[backend]) throw new StudioError(409, notReady[backend]);
    },
  };
}

beforeEach(async () => {
  file = path.join(await mkdtemp(path.join(tmpdir(), 'b-studio-rules-')), 'backend-rules.json');
  process.env.JANGSEUNG_BACKEND_RULES_FILE = file;
  resetBackendRulesCache();
});

afterEach(() => {
  if (saved === undefined) delete process.env.JANGSEUNG_BACKEND_RULES_FILE;
  else process.env.JANGSEUNG_BACKEND_RULES_FILE = saved;
  resetBackendRulesCache();
});

describe('규칙 저장', () => {
  it('파일이 없으면 빈 규칙이다', () => {
    expect(readBackendRules(deps())).toEqual({ rules: { rules: [] } });
  });

  it('검사한 규칙만 0600 파일로 남기고 다시 읽는다', async () => {
    saveBackendRules({ rules: [{ when: { risk: 'high' }, backend: 'claude-code', model: 'opus' }], fallback: { backend: 'codex' } }, deps());
    expect(((await stat(file)).mode & 0o777).toString(8)).toBe('600');
    resetBackendRulesCache();
    expect(readBackendRules(deps()).rules).toEqual({ rules: [{ when: { risk: 'high' }, backend: 'claude-code', model: 'opus' }], fallback: { backend: 'codex' } });
    expect(JSON.parse(await readFile(file, 'utf8'))).toMatchObject({ fallback: { backend: 'codex' } });
  });

  it('틀린 규칙은 400으로 거부하고 파일을 바꾸지 않는다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }] }, deps());
    expect(() => saveBackendRules({ rules: [{ when: {}, backend: 'gemini' }] }, deps())).toThrow(StudioError);
    expect(JSON.parse(await readFile(file, 'utf8'))).toEqual({ rules: [{ when: {}, backend: 'codex' }] });
  });

  it('파일이 깨졌거나 이제 허용하지 않는 백엔드를 가리키면 규칙 화면에 그 까닭을 알린다', async () => {
    await writeFile(file, JSON.stringify({ rules: [{ when: {}, backend: 'gemini' }] }));
    const read = readBackendRules(deps());
    expect(read.rules).toEqual({ rules: [] });
    expect(read.error).toContain('규칙 1: 이 스튜디오가 허용하지 않는 백엔드입니다: gemini');
  });
});

/**
 * 규칙 파일을 쓰지 못하면(#1866) 규칙으로 고르는 요청을 409로 거절한다. 규칙 없이(서버 기본으로) 고르지 않는다.
 * 글에는 무엇이 틀렸는지만 싣고 서버 경로·파일 내용은 싣지 않는다
 */
describe('쓸 수 없는 규칙 파일(#1866)', () => {
  const ask = (fake = deps()) => chooseBackend({ request: '고쳐 줘', intent: 'build', cwd: '/p' }, fake);
  const refusal = (detail: string) => `저장한 규칙을 쓸 수 없어 요청을 보내지 않았습니다. ${detail}. 규칙을 고쳐 저장한 뒤 다시 보내세요`;

  it('깨진 JSON은 409이고 로그인 확인도 하지 않는다', async () => {
    await writeFile(file, '{"rules":[{"backend":"codex"');
    const fake = deps();
    await expect(ask(fake)).rejects.toMatchObject({ status: 409, message: refusal('규칙 파일이 JSON이 아닙니다') });
    expect(fake.checked).toEqual([]);
  });

  it('형식이 틀린 규칙은 몇 번째 규칙의 무엇이 틀렸는지 실어 409', async () => {
    await writeFile(file, JSON.stringify({ rules: [{ backend: 'codex' }, { when: { risk: 'low' }, backend: 'codex' }] }));
    await expect(ask()).rejects.toMatchObject({ status: 409, message: refusal('규칙 2: risk는 high나 normal이어야 합니다') });
  });

  it('허용 목록에 없는 백엔드는 그 이름을 싣고, 모르는 이름은 싣지 않는다', async () => {
    await writeFile(file, JSON.stringify({ rules: [{ backend: 'codex' }], fallback: { backend: 'gemini' } }));
    await expect(ask()).rejects.toMatchObject({ status: 409, message: refusal('기본값: 이 스튜디오가 허용하지 않는 백엔드입니다: gemini') });
    await writeFile(file, JSON.stringify({ rules: [{ backend: '<비밀 메모>' }] }));
    await expect(ask()).rejects.toMatchObject({ status: 409, message: refusal('규칙 1: 이 스튜디오가 허용하지 않는 백엔드입니다(알 수 없는 백엔드 이름)') });
  });

  it('읽지 못하는 자리(폴더)는 409이고 글에 서버 경로가 없다', async () => {
    await mkdir(file);
    const error = await ask().catch((caught: unknown) => caught);
    expect(error).toMatchObject({ status: 409, message: refusal('규칙 파일을 읽지 못했습니다') });
    expect((error as Error).message).not.toContain(path.dirname(file));
  });

  it('파일이 없으면 규칙이 없는 것이라 서버 기본으로 고른다', async () => {
    await expect(ask()).resolves.toMatchObject({ backend: 'claude-code', rule: 'default' });
  });

  it('고친 파일은 다시 읽어 그 규칙으로 고른다(서버를 다시 띄우지 않아도)', async () => {
    await writeFile(file, '{');
    await expect(ask()).rejects.toMatchObject({ status: 409 });
    await writeFile(file, JSON.stringify({ rules: [{ backend: 'codex', model: 'o3' }] }));
    await expect(ask()).resolves.toMatchObject({ backend: 'codex', model: 'o3', rule: 0 });
  });

  it('바깥에서 바꾼 규칙도 다시 읽고, 바뀌지 않았으면 캐시를 쓴다', async () => {
    await expect(ask()).resolves.toMatchObject({ rule: 'default' });
    await writeFile(file, JSON.stringify({ rules: [{ backend: 'codex' }] }));
    await expect(ask()).resolves.toMatchObject({ backend: 'codex', rule: 0 });
    // 파일이 그대로면 읽지 않는다: 허용 목록이 달라져도 캐시한 규칙이다
    const narrower: RoutingDeps = { ...deps(), allowed: () => ['claude-code'] };
    expect(readBackendRules(narrower).rules).toEqual({ rules: [{ when: {}, backend: 'codex' }] });
    // 이름을 바꿔 끼운 새 파일(크기가 같다)도 다른 파일로 본다
    await writeFile(`${file}.next`, JSON.stringify({ rules: [{ backend: 'zzzzz' }] }));
    await rename(`${file}.next`, file);
    await expect(ask()).rejects.toMatchObject({ status: 409 });
  });

  it('규칙 화면은 깨진 파일의 까닭을 받는다', async () => {
    await writeFile(file, '{');
    expect(readBackendRules(deps()).error).toMatch(/^저장한 규칙을 쓰지 못했습니다\. 고칠 때까지 규칙으로 보내는 요청은 거절합니다: /);
  });

  it('서버 설정(허용 목록)이 틀린 것은 규칙 파일 탓으로 거절하지 않는다(뒤에서 500)', async () => {
    await writeFile(file, JSON.stringify({ rules: [{ backend: 'codex' }] }));
    const broken: RoutingDeps = {
      ...deps(),
      allowed: () => {
        throw new StudioError(500, 'JANGSEUNG_BACKENDS에 알 수 없는 백엔드가 있습니다: nope');
      },
    };
    await expect(chooseBackend({ request: '고쳐 줘', intent: 'build', cwd: '/p' }, broken)).rejects.toMatchObject({ status: 500 });
  });

  it('직접 고르기는 규칙 파일을 보지 않는다', async () => {
    await writeFile(file, '{');
    await expect(chooseDirect({ backend: 'codex', request: '고쳐 줘', intent: 'build', cwd: '/p' }, deps())).resolves.toMatchObject({ backend: 'codex', rule: 'direct' });
  });
});

describe('chooseBackend', () => {
  it('맞는 첫 규칙의 백엔드와 모델을 고르고 작업 종류를 함께 돌려준다', async () => {
    saveBackendRules({ rules: [{ when: { risk: 'high' }, backend: 'claude-code', model: 'opus' }, { when: {}, backend: 'codex' }] }, deps());
    const fake = deps();
    const decision = await chooseBackend({ request: '결제 완료 화면을 만들어 줘', intent: 'build', cwd: '/p' }, fake);
    expect(decision).toMatchObject({ backend: 'claude-code', model: 'opus', rule: 0, kind: { complexity: 'simple', risk: 'high' }, skipped: [] });
    expect(fake.checked).toEqual(['claude-code']);
  });

  it('로그인되지 않은 백엔드는 까닭을 남기고 건너뛰어 다음 후보로 간다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }], fallback: { backend: 'commandcode' } }, deps());
    const decision = await chooseBackend({ request: '버튼 글자를 바꿔 줘', intent: 'build', cwd: '/p' }, deps({ codex: '로컬 Codex를 쓸 수 없습니다: 로그인 필요' }));
    expect(decision).toMatchObject({ backend: 'commandcode', rule: 'fallback' });
    expect(decision.skipped).toEqual([{ rule: 0, backend: 'codex', reason: '로컬 Codex를 쓸 수 없습니다: 로그인 필요' }]);
  });

  it('규칙도 기본값도 맞지 않으면 서버의 기본 백엔드로 간다', async () => {
    const decision = await chooseBackend({ request: '버튼 글자를 바꿔 줘', intent: 'build', cwd: '/p' }, deps());
    expect(decision).toMatchObject({ backend: 'claude-code', rule: 'default' });
  });

  it('후보가 모두 로그인 전이면 409로 각 까닭을 알린다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }] }, deps());
    await expect(chooseBackend({ request: '고쳐 줘', intent: 'build', cwd: '/p' }, deps({ codex: 'Codex 로그인 필요', 'claude-code': 'Claude 로그인 필요' }))).rejects.toMatchObject({
      status: 409,
      message: expect.stringContaining('Codex 로그인 필요'),
    });
  });

  it('같은 백엔드가 후보에 두 번 나오면 로그인을 한 번만 확인한다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }, { when: {}, backend: 'codex', model: 'x' }] }, deps());
    const fake = deps({ codex: '안 됨' });
    await chooseBackend({ request: '고쳐 줘', intent: 'build', cwd: '/p' }, fake);
    expect(fake.checked).toEqual(['codex', 'claude-code']);
  });
});

describe('previewBackend', () => {
  it('로그인을 확인하지 않고 첫 후보와 규칙 설명을 돌려준다', () => {
    saveBackendRules({ rules: [{ when: { keywords: ['README'] }, backend: 'commandcode' }] }, deps());
    const fake = deps();
    expect(previewBackend({ request: 'README 고쳐 줘', intent: 'build' }, fake)).toMatchObject({ backend: 'commandcode', rule: 0, matched: '"README" 포함', kind: { complexity: 'simple', risk: 'normal' } });
    expect(previewBackend({ request: '버튼', intent: 'build' }, fake)).toMatchObject({ backend: 'claude-code', rule: 'default', matched: '맞는 규칙 없음' });
    expect(fake.checked).toEqual([]);
  });
});

describe('chooseDirect', () => {
  it('규칙을 보지 않고 고른 AI와 모델을 쓰며, 직접 고름으로 남긴다', async () => {
    saveBackendRules({ rules: [{ when: {}, backend: 'codex' }] }, deps());
    const fake = deps();
    const decision = await chooseDirect({ backend: 'commandcode', model: 'm1', request: '결제 화면 고쳐 줘', intent: 'build', cwd: '/p' }, fake);
    expect(decision).toEqual({ backend: 'commandcode', model: 'm1', rule: 'direct', matched: '직접 고름', kind: { complexity: 'simple', risk: 'high' }, skipped: [] });
    expect(fake.checked).toEqual(['commandcode']);
  });

  it('허용하지 않는 AI는 400, 로그인 전이면 다음 후보로 넘어가지 않고 409', async () => {
    await expect(chooseDirect({ backend: 'gemini', request: '고쳐 줘', intent: 'build', cwd: '/p' }, deps())).rejects.toMatchObject({ status: 400 });
    const fake = deps({ codex: 'Codex 로그인 필요' });
    await expect(chooseDirect({ backend: 'codex', request: '고쳐 줘', intent: 'build', cwd: '/p' }, fake)).rejects.toMatchObject({ status: 409, message: expect.stringContaining('Codex 로그인 필요') });
    expect(fake.checked).toEqual(['codex']);
  });
});

describe('계정까지 고르기(#885)', () => {
  function accountDeps(notReady: Record<string, string> = {}): RoutingDeps & { checked: string[] } {
    const checked: string[] = [];
    return {
      checked,
      allowed: () => ['claude-code', 'codex'],
      defaultBackend: () => 'claude-code',
      async ready(backend, _cwd, accountId) {
        const key = accountId ? `${backend}:${accountId}` : backend;
        checked.push(key);
        if (notReady[key]) throw new StudioError(409, notReady[key]);
      },
    };
  }

  it('규칙의 계정으로 로그인을 확인하고, 그 계정이 안 되면 같은 CLI의 다음 후보로 간다', async () => {
    const deps = accountDeps({ 'codex:acct-aaaaaaaa': '로그인돼 있지 않습니다' });
    saveBackendRules({ rules: [{ backend: 'codex', accountId: 'acct-aaaaaaaa' }, { backend: 'codex', accountId: 'acct-bbbbbbbb' }] }, deps);
    const decision = await chooseBackend({ request: '고쳐 줘', intent: 'build', cwd: '/work' }, deps);
    expect(decision).toMatchObject({ backend: 'codex', accountId: 'acct-bbbbbbbb', rule: 1 });
    expect(decision.skipped).toEqual([{ rule: 0, backend: 'codex', accountId: 'acct-aaaaaaaa', reason: '로그인돼 있지 않습니다' }]);
    expect(deps.checked).toEqual(['codex:acct-aaaaaaaa', 'codex:acct-bbbbbbbb']);
  });

  it('미리보기도 계정을 돌려준다', () => {
    const deps = accountDeps();
    saveBackendRules({ rules: [], fallback: { backend: 'codex', accountId: 'acct-aaaaaaaa' } }, deps);
    expect(previewBackend({ request: '고쳐 줘', intent: 'build' }, deps)).toMatchObject({ backend: 'codex', accountId: 'acct-aaaaaaaa', rule: 'fallback' });
  });

  it('직접 고를 때도 계정을 받고, 그 계정으로 로그인을 확인한다', async () => {
    const deps = accountDeps();
    expect(await chooseDirect({ backend: 'codex', accountId: 'acct-aaaaaaaa', request: 'x', intent: 'build', cwd: '/work' }, deps)).toMatchObject({ backend: 'codex', accountId: 'acct-aaaaaaaa', rule: 'direct' });
    expect(deps.checked).toEqual(['codex:acct-aaaaaaaa']);
  });
});
