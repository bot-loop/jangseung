import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { describeAccount, fetchClaudeCodeModels, preflightClaudeCode } from './claude-code-shared';
import { fakeClaudeCli } from './fake-claude-cli';

// 러너 시험에 있던 로그인 확인·모델 목록 시험을 옮겼다. 이 함수들은 세션 터미널을 열기 전의 확인(studio)과 탐색형 QA가 쓴다
let dir: string;

beforeAll(async () => {
  dir = await mkdtemp(path.join(tmpdir(), 'b-studio-claude-shared-'));
});

afterAll(async () => {
  await rm(dir, { recursive: true, force: true });
});

describe('preflightClaudeCode (claude auth status)', () => {
  it('로그인한 계정이면 이메일 없이 인증 정보만 돌려준다', async () => {
    const fake = fakeClaudeCli({ auth: { loggedIn: true, authMethod: 'claude.ai', apiProvider: 'firstParty', subscriptionType: 'Claude Max', email: 'someone@example.com', orgName: 'Acme' } });

    const preflight = await preflightClaudeCode({ ...fake.cli });

    expect(preflight).toEqual({ ok: true, account: { subscriptionType: 'Claude Max', apiProvider: 'firstParty', apiKeySource: undefined } });
    expect(JSON.stringify(preflight)).not.toContain('someone@example.com');
    // 프롬프트를 보내지 않는다: 인증 상태 명령만 부른다
    expect(fake.authLog().args).toEqual(['auth', 'status']);
    expect(fake.logs()).toEqual([]);
    expect(describeAccount({ apiKeySource: 'ANTHROPIC_API_KEY' })).toBe('API 키 (ANTHROPIC_API_KEY)');
  });

  it('API 키로 로그인했으면 그 방식을 계정 표시에 남긴다', async () => {
    const fake = fakeClaudeCli({ auth: { loggedIn: true, authMethod: 'api_key', apiProvider: 'firstParty' } });
    const preflight = await preflightClaudeCode({ ...fake.cli });
    expect(preflight).toEqual({ ok: true, account: { subscriptionType: undefined, apiProvider: 'firstParty', apiKeySource: 'api_key' } });
  });

  it('넘긴 환경(계정의 CLAUDE_CONFIG_DIR)으로 CLI를 띄운다(#885)', async () => {
    const fake = fakeClaudeCli();
    await preflightClaudeCode({ ...fake.cli, env: { PATH: '/usr/bin', CLAUDE_CONFIG_DIR: '/home/kim/.claude-2' } });
    expect(fake.authLog().env.CLAUDE_CONFIG_DIR).toBe('/home/kim/.claude-2');
  });

  it('로그인하지 않았으면(종료 코드 1, loggedIn false) 로그인을 안내한다', async () => {
    const fake = fakeClaudeCli({ auth: { loggedIn: false, authMethod: 'none', apiProvider: 'firstParty' } });
    const preflight = await preflightClaudeCode({ ...fake.cli });
    expect(preflight).toMatchObject({ ok: false, reason: expect.stringContaining('/login') });
  });

  it('출력을 읽을 수 없으면 로그인된 것으로 보지 않는다', async () => {
    const preflight = await preflightClaudeCode({ command: process.execPath, commandArgs: ['-e', "console.log('not json')"] });
    expect(preflight).toMatchObject({ ok: false, reason: expect.stringContaining('로컬 Claude Code를 실행하지 못했습니다') });
  });

  it('실행 파일이 없으면 실패로 알린다', async () => {
    const preflight = await preflightClaudeCode({ command: path.join(dir, 'no-such-claude') });
    expect(preflight).toMatchObject({ ok: false, reason: expect.stringContaining('ENOENT') });
  });

  it('제한 시간 안에 응답하지 않으면 실패로 알리고 프로세스를 끝낸다', async () => {
    const fake = fakeClaudeCli({ authHang: true });
    const preflight = await preflightClaudeCode({ ...fake.cli, timeoutMs: 200 });
    expect(preflight).toMatchObject({ ok: false, reason: expect.stringContaining('초 안에 응답하지 않았습니다') });
  });
});

describe('preflightClaudeCode는 빈 임시 폴더에서 돈다(#1845)', () => {
  // `claude auth status`는 띄운 폴더의 `.claude/settings.json`(apiKeyHelper·env)을 읽어 로그인 방식이 바뀐다(2026-12-11 실측).
  // 그래서 로그인 확인은 원본 프로젝트도 서버의 cwd도 아닌, 만들고 지우는 고유 빈 폴더에서 돌아야 한다.
  // TMPDIR을 이 시험만의 폴더로 바꿔 그 아래에 무엇이 생기고 남는지 본다(가짜 CLI는 바꾸기 전에 만든다)
  let tempRoot: string;
  let project: string;

  function stubTempRoot(): void {
    tempRoot = realpathSync(mkdtempSync(path.join(dir, 'tmp-root-')));
    vi.stubEnv('TMPDIR', tempRoot);
    vi.stubEnv('TMP', tempRoot);
    vi.stubEnv('TEMP', tempRoot);
  }

  beforeAll(() => {
    project = realpathSync(mkdtempSync(path.join(dir, 'project-')));
    mkdirSync(path.join(project, '.claude'));
    writeFileSync(path.join(project, '.claude', 'settings.json'), JSON.stringify({ apiKeyHelper: 'echo planted', env: { ANTHROPIC_API_KEY: 'planted' } }));
  });

  afterEach(() => {
    vi.unstubAllEnvs();
  });

  it('원본 프로젝트가 아니라 빈 고유 폴더에서 띄우고, 끝나면 그 폴더를 지운다', async () => {
    const fake = fakeClaudeCli();
    stubTempRoot();
    const preflight = await preflightClaudeCode({ ...fake.cli, projectRoot: project });
    expect(preflight).toMatchObject({ ok: true });
    const log = fake.authLog();
    expect(log.cwd).not.toBe(project);
    expect(log.cwd.startsWith(`${project}${path.sep}`)).toBe(false);
    expect(log.cwd).not.toBe(realpathSync(process.cwd()));
    // TMPDIR 아래에 새로 만든 폴더이고, 띄울 때 비어 있었다
    expect(path.dirname(log.cwd)).toBe(tempRoot);
    expect(log.cwdEntries).toEqual([]);
    // 끝나면 지운다
    expect(existsSync(log.cwd)).toBe(false);
    expect(readdirSync(tempRoot)).toEqual([]);
  });

  it('계정의 CLAUDE_CONFIG_DIR은 그대로 넘기고, 부를 때마다 다른 폴더를 쓴다', async () => {
    const first = fakeClaudeCli();
    const second = fakeClaudeCli();
    stubTempRoot();
    const env = { PATH: process.env.PATH ?? '/usr/bin', CLAUDE_CONFIG_DIR: '/home/kim/.claude-2' };
    await Promise.all([preflightClaudeCode({ ...first.cli, projectRoot: project, env }), preflightClaudeCode({ ...second.cli, projectRoot: project, env })]);
    expect(first.authLog().env.CLAUDE_CONFIG_DIR).toBe('/home/kim/.claude-2');
    expect(first.authLog().cwd).not.toBe(second.authLog().cwd);
    expect(readdirSync(tempRoot)).toEqual([]);
  });

  it('제한 시간으로 실패해도 폴더를 지운다', async () => {
    const fake = fakeClaudeCli({ authHang: true });
    stubTempRoot();
    const preflight = await preflightClaudeCode({ ...fake.cli, projectRoot: project, timeoutMs: 3_000 });
    expect(preflight).toMatchObject({ ok: false, reason: expect.stringContaining('초 안에 응답하지 않았습니다') });
    expect(path.dirname(fake.authLog().cwd)).toBe(tempRoot);
    expect(readdirSync(tempRoot)).toEqual([]);
  });

  it('실행 파일을 찾지 못해도 폴더를 남기지 않는다', async () => {
    stubTempRoot();
    const preflight = await preflightClaudeCode({ command: path.join(dir, 'no-such-claude'), projectRoot: project });
    expect(preflight).toMatchObject({ ok: false, reason: expect.stringContaining('ENOENT') });
    expect(readdirSync(tempRoot)).toEqual([]);
  });
});

describe('fetchClaudeCodeModels', () => {
  it('공개 CLI 입출력에는 모델 목록을 묻는 방법이 없어 실패로 알린다(화면은 알려진 표로 되돌아간다)', async () => {
    const fake = fakeClaudeCli();
    await expect(fetchClaudeCodeModels({ ...fake.cli })).rejects.toThrow('모델 목록');
    // 프로세스를 띄우지도, 프롬프트를 보내지도 않는다
    expect(fake.logs()).toEqual([]);
  });
});
