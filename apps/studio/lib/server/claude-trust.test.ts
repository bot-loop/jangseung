import { execFileSync } from 'node:child_process';
import { chmod, mkdir, mkdtemp, open, readdir, readFile, realpath, rm, stat, symlink, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createRequire } from 'node:module';
import { claudeConfigFile, execSurfaceChange, sameJsonTokens, sourceFolderTrusted, trustSessionFolder, untrustSessionFolders } from './claude-trust';

const require = createRequire(import.meta.url);

// 실제 ~/.claude.json이나 CLAUDE_CONFIG_DIR을 건드리지 않는다: 모든 경로를 임시 폴더 안에 둔다
let base: string;
let sessionsRoot: string;
let configDir: string;
let configFile: string;

const sessionDir = (name: string) => path.join(sessionsRoot, name);

async function makeSession(name: string): Promise<string> {
  const dir = sessionDir(name);
  await mkdir(dir, { recursive: true });
  return dir;
}

async function writeConfig(value: unknown, trailingNewline = false): Promise<string> {
  const text = JSON.stringify(value, null, 2) + (trailingNewline ? '\n' : '');
  await writeFile(configFile, text, { mode: 0o600 });
  return text;
}

/** 시험이 읽는 설정 파일의 꼴 */
interface ConfigShape {
  projects: Record<string, { hasTrustDialogAccepted?: boolean; [key: string]: unknown }>;
  [key: string]: unknown;
}

async function readConfig(): Promise<ConfigShape> {
  return JSON.parse(await readFile(configFile, 'utf8'));
}

beforeEach(async () => {
  base = await mkdtemp(path.join(tmpdir(), 'b-studio-claude-trust-'));
  sessionsRoot = path.join(base, 'sessions');
  configDir = path.join(base, 'account');
  configFile = path.join(configDir, '.claude.json');
  await mkdir(sessionsRoot, { recursive: true });
  await mkdir(configDir, { recursive: true });
});

afterEach(async () => {
  await rm(base, { recursive: true, force: true });
});

describe('설정 파일 위치', () => {
  it('계정 폴더가 있으면 그 폴더의 .claude.json이다', () => {
    expect(claudeConfigFile('/acct', { CLAUDE_CONFIG_DIR: '/env', JANGSEUNG_TERMINAL_ENV: 'CLAUDE_CONFIG_DIR' }, '/home/u')).toBe('/acct/.claude.json');
  });

  it('기본 계정은 홈의 .claude.json이다. 서버의 CLAUDE_CONFIG_DIR은 터미널에 넘기기로 한 때만 따른다', () => {
    expect(claudeConfigFile(undefined, {}, '/home/u')).toBe('/home/u/.claude.json');
    // 터미널에는 정해 둔 이름만 넘어가므로 서버의 CLAUDE_CONFIG_DIR을 claude는 보지 못한다
    expect(claudeConfigFile(undefined, { CLAUDE_CONFIG_DIR: '/env' }, '/home/u')).toBe('/home/u/.claude.json');
    expect(claudeConfigFile(undefined, { CLAUDE_CONFIG_DIR: '/env', JANGSEUNG_TERMINAL_ENV: 'HTTPS_PROXY, CLAUDE_CONFIG_DIR' }, '/home/u')).toBe('/env/.claude.json');
    expect(claudeConfigFile(undefined, { CLAUDE_CONFIG_DIR: '  ', JANGSEUNG_TERMINAL_ENV: 'CLAUDE_CONFIG_DIR' }, '/home/u')).toBe('/home/u/.claude.json');
  });

  it('JANGSEUNG_CLAUDE_CONFIG_DIR가 있으면 기본 계정은 그 폴더를 쓰고, 계정 폴더가 우선한다', () => {
    expect(claudeConfigFile(undefined, { JANGSEUNG_CLAUDE_CONFIG_DIR: '/shell-set' }, '/home/u')).toBe('/shell-set/.claude.json');
    expect(claudeConfigFile('/acct', { JANGSEUNG_CLAUDE_CONFIG_DIR: '/shell-set' }, '/home/u')).toBe('/acct/.claude.json');
  });
});

describe('신뢰 기록 쓰기', () => {
  it('세션 폴더를 realpath 키로 적고, 다른 값은 그대로 둔다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    await writeConfig({ numStartups: 7, projects: { '/other': { hasTrustDialogAccepted: false, allowedTools: ['x'] } }, theme: 'dark' });
    const result = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(result.ok).toBe(true);
    const after = await readConfig();
    const { realpath } = await import('node:fs/promises');
    expect(after.projects[await realpath(dir)]).toEqual({ hasTrustDialogAccepted: true });
    expect(after.projects['/other']).toEqual({ hasTrustDialogAccepted: false, allowedTools: ['x'] });
    expect(after.numStartups).toBe(7);
    expect(after.theme).toBe('dark');
    expect(Object.keys(after)).toEqual(['numStartups', 'projects', 'theme']);
  });

  it('이미 적힌 항목의 다른 값은 지키고 hasTrustDialogAccepted만 true로 한다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    const { realpath } = await import('node:fs/promises');
    await writeConfig({ projects: { [await realpath(dir)]: { hasTrustDialogAccepted: false, lastCost: 1.5 } } });
    expect((await trustSessionFolder(dir, { sessionsRoot, configDir })).ok).toBe(true);
    expect((await readConfig()).projects[await realpath(dir)]).toEqual({ hasTrustDialogAccepted: true, lastCost: 1.5 });
  });

  it('들여쓰기와 끝의 줄바꿈 꼴을 지키고, 바꿀 것이 없으면 파일을 다시 쓰지 않는다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    const { realpath } = await import('node:fs/promises');
    const text = await writeConfig({ a: 1, projects: {} }, true);
    await trustSessionFolder(dir, { sessionsRoot, configDir });
    const after = await readFile(configFile, 'utf8');
    expect(after.endsWith('\n')).toBe(true);
    expect(after).toContain('\n  "projects": {');
    expect(after.startsWith(text.slice(0, text.indexOf('"projects"')))).toBe(true);
    // 두 번째 호출은 바꿀 것이 없다: mtime을 과거로 돌려 두고 다시 쓰지 않았는지 본다
    const past = new Date(1_000_000_000_000);
    await utimes(configFile, past, past);
    const second = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(second).toMatchObject({ ok: true, changed: false });
    expect((await stat(configFile)).mtimeMs).toBe(past.getTime());
    expect(await readFile(configFile, 'utf8')).toBe(after);
    expect((await readConfig()).projects[await realpath(dir)].hasTrustDialogAccepted).toBe(true);
  });

  it('파일 권한을 원본과 같게 둔다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    await writeConfig({ projects: {} });
    await chmod(configFile, 0o640);
    expect((await trustSessionFolder(dir, { sessionsRoot, configDir })).ok).toBe(true);
    expect((await stat(configFile)).mode & 0o777).toBe(0o640);
  });

  it('임시 파일을 남기지 않는다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    await writeConfig({ projects: {} });
    await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  });

  it('설정 파일이 링크면 링크를 지키고 가리키는 파일을 고친다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    const real = path.join(base, 'dotfiles.json');
    await writeFile(real, JSON.stringify({ projects: {} }, null, 2));
    await symlink(real, configFile);
    expect((await trustSessionFolder(dir, { sessionsRoot, configDir })).ok).toBe(true);
    expect((await stat(configFile)).isFile()).toBe(true);
    const { lstat, realpath } = await import('node:fs/promises');
    expect((await lstat(configFile)).isSymbolicLink()).toBe(true);
    expect(JSON.parse(await readFile(real, 'utf8')).projects[await realpath(dir)].hasTrustDialogAccepted).toBe(true);
  });
});

describe('쓰지 않는 경우(fail-closed)', () => {
  it('설정 파일이 없으면 만들지 않는다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    const result = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(result.ok).toBe(false);
    expect(await readdir(configDir)).toEqual([]);
  });

  it('JSON이 깨졌으면 건드리지 않는다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    await writeFile(configFile, '{ "projects": ');
    const result = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(result.ok).toBe(false);
    expect(await readFile(configFile, 'utf8')).toBe('{ "projects": ');
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  });

  it('최상위가 객체가 아니거나 projects가 객체가 아니면 쓰지 않는다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    for (const body of ['[]', 'null', '{"projects": []}', '{"projects": "x"}']) {
      await writeFile(configFile, body);
      expect((await trustSessionFolder(dir, { sessionsRoot, configDir })).ok).toBe(false);
      expect(await readFile(configFile, 'utf8')).toBe(body);
    }
  });

  it('다시 써도 같은 글이 되지 않는 꼴(우리가 바꾸지 않는 값까지 바뀔 수 있는 파일)은 쓰지 않는다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    const body = '{"a":1,\n  "big": 12345678901234567890,\n  "projects": {}}';
    await writeFile(configFile, body);
    const result = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(result.ok).toBe(false);
    expect(await readFile(configFile, 'utf8')).toBe(body);
  });

  it('세션 폴더 루트 밖의 경로는 적지 않는다', async () => {
    await writeConfig({ projects: {} });
    const before = await readFile(configFile, 'utf8');
    const outside = path.join(base, 'outside');
    await mkdir(outside, { recursive: true });
    const inside = await makeSession('proj-aaaa1111');
    const cases = [
      outside,
      sessionsRoot,
      base,
      path.join(sessionsRoot, '..', 'outside'),
      path.join(inside, '..', '..', 'outside'),
      path.join(sessionsRoot, 'missing-dir'),
      '/',
      '',
    ];
    for (const folder of cases) {
      const result = await trustSessionFolder(folder, { sessionsRoot, configDir });
      expect(result.ok, folder).toBe(false);
    }
    expect(await readFile(configFile, 'utf8')).toBe(before);
  });

  it('루트 안의 링크가 루트 밖을 가리키면 적지 않는다', async () => {
    await writeConfig({ projects: {} });
    const before = await readFile(configFile, 'utf8');
    const outside = path.join(base, 'outside');
    await mkdir(path.join(outside, 'deep'), { recursive: true });
    await symlink(outside, path.join(sessionsRoot, 'link-out'));
    expect((await trustSessionFolder(path.join(sessionsRoot, 'link-out'), { sessionsRoot, configDir })).ok).toBe(false);
    expect((await trustSessionFolder(path.join(sessionsRoot, 'link-out', 'deep'), { sessionsRoot, configDir })).ok).toBe(false);
    expect(await readFile(configFile, 'utf8')).toBe(before);
  });

  it('루트 안의 링크가 루트 안을 가리켜도 링크 경로로는 적지 않는다(경로 꼴이 달라진다)', async () => {
    await writeConfig({ projects: {} });
    const target = await makeSession('proj-target');
    await symlink(target, path.join(sessionsRoot, 'alias'));
    expect((await trustSessionFolder(path.join(sessionsRoot, 'alias'), { sessionsRoot, configDir })).ok).toBe(false);
  });

  it('대소문자만 다른 경로는 적지 않는다(대소문자를 구분하지 않는 볼륨에서도, 구분하는 볼륨에서도)', async () => {
    await writeConfig({ projects: {} });
    const before = await readFile(configFile, 'utf8');
    await makeSession('proj-aaaa1111');
    const result = await trustSessionFolder(path.join(sessionsRoot, 'PROJ-AAAA1111'), { sessionsRoot, configDir });
    expect(result.ok).toBe(false);
    expect(await readFile(configFile, 'utf8')).toBe(before);
  });
});

describe('경쟁', () => {
  it('바꿔치기 직전에 파일이 바뀌면 다시 읽어 되풀이하고, 그 사이 바뀐 값을 지킨다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    const { realpath } = await import('node:fs/promises');
    await writeConfig({ counter: 1, projects: {} });
    let interfered = 0;
    const result = await trustSessionFolder(dir, {
      sessionsRoot,
      configDir,
      beforeCommit: async () => {
        // claude가 그 사이 같은 파일을 다시 썼다고 흉내 낸다(첫 시도에서만)
        if (interfered++ > 0) return;
        const current = JSON.parse(await readFile(configFile, 'utf8'));
        current.counter = 2;
        current.projects['/claude-wrote'] = { hasTrustDialogAccepted: true };
        await writeFile(configFile, JSON.stringify(current, null, 2));
      },
    });
    expect(result.ok).toBe(true);
    expect(interfered).toBe(2);
    const after = await readConfig();
    expect(after.counter).toBe(2);
    expect(after.projects['/claude-wrote']).toEqual({ hasTrustDialogAccepted: true });
    expect(after.projects[await realpath(dir)].hasTrustDialogAccepted).toBe(true);
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  });

  it('같은 내용으로 mtime만 바뀌어도 바뀐 것으로 본다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    await writeConfig({ projects: {} });
    let touched = 0;
    const result = await trustSessionFolder(dir, {
      sessionsRoot,
      configDir,
      beforeCommit: async () => {
        if (touched++ > 0) return;
        const later = new Date(Date.now() + 60_000);
        await utimes(configFile, later, later);
      },
    });
    expect(result.ok).toBe(true);
    expect(touched).toBe(2);
  });

  it('계속 바뀌면 상한까지 되풀이한 뒤 쓰지 않고 실패로 알린다', async () => {
    const dir = await makeSession('proj-aaaa1111');
    await writeConfig({ n: 0, projects: {} });
    let attempts = 0;
    const result = await trustSessionFolder(dir, {
      sessionsRoot,
      configDir,
      maxAttempts: 3,
      beforeCommit: async () => {
        attempts += 1;
        const current = JSON.parse(await readFile(configFile, 'utf8'));
        current.n = attempts;
        await writeFile(configFile, JSON.stringify(current, null, 2));
      },
    });
    expect(result.ok).toBe(false);
    expect(attempts).toBe(3);
    const after = await readConfig();
    expect(after.projects).toEqual({});
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  });

  it('동시에 여러 세션을 적어도 서로의 항목을 잃지 않는다', async () => {
    const dirs = await Promise.all(Array.from({ length: 8 }, (_, i) => makeSession(`proj-0000000${i}`)));
    await writeConfig({ projects: {} });
    const results = await Promise.all(dirs.map((dir) => trustSessionFolder(dir, { sessionsRoot, configDir })));
    expect(results.every((r) => r.ok)).toBe(true);
    const { realpath } = await import('node:fs/promises');
    const after = await readConfig();
    for (const dir of dirs) expect(after.projects[await realpath(dir)]?.hasTrustDialogAccepted).toBe(true);
  });
});

describe('신뢰 기록 지우기', () => {
  it('그 세션 폴더와 그 아래 키만 지우고 다른 항목은 그대로 둔다', async () => {
    const a = await makeSession('proj-aaaa1111');
    const b = await makeSession('proj-bbbb2222');
    await writeConfig({ keep: true, projects: { '/other': { hasTrustDialogAccepted: true } } });
    await trustSessionFolder(a, { sessionsRoot, configDir });
    await trustSessionFolder(b, { sessionsRoot, configDir });
    const { realpath } = await import('node:fs/promises');
    // claude가 하위 폴더 키를 따로 만들었다고 본다
    const current = await readConfig();
    current.projects[path.join(await realpath(a), 'sub')] = { hasTrustDialogAccepted: true };
    await writeFile(configFile, JSON.stringify(current, null, 2));

    const result = await untrustSessionFolders(a, { sessionsRoot, configDir });
    expect(result.ok).toBe(true);
    const after = await readConfig();
    expect(Object.keys(after.projects).sort()).toEqual(['/other', await realpath(b)].sort());
    expect(after.keep).toBe(true);
  });

  it('접두사만 같은 다른 세션 폴더는 지우지 않는다', async () => {
    const a = await makeSession('proj-aaaa1111');
    const longer = await makeSession('proj-aaaa11112');
    await writeConfig({ projects: {} });
    await trustSessionFolder(a, { sessionsRoot, configDir });
    await trustSessionFolder(longer, { sessionsRoot, configDir });
    await untrustSessionFolders(a, { sessionsRoot, configDir });
    const { realpath } = await import('node:fs/promises');
    expect(Object.keys((await readConfig()).projects)).toEqual([await realpath(longer)]);
  });

  it('폴더가 이미 지워졌어도 경로 글자로 그 키를 지운다', async () => {
    const a = await makeSession('proj-aaaa1111');
    await writeConfig({ projects: {} });
    await trustSessionFolder(a, { sessionsRoot, configDir });
    await rm(a, { recursive: true });
    expect((await untrustSessionFolders(a, { sessionsRoot, configDir })).ok).toBe(true);
    expect((await readConfig()).projects).toEqual({});
  });

  it('세션 폴더 루트 밖 경로로는 아무것도 지우지 않는다', async () => {
    await writeConfig({ projects: { '/other': { hasTrustDialogAccepted: true }, [base]: { hasTrustDialogAccepted: true } } });
    const before = await readFile(configFile, 'utf8');
    for (const folder of [base, sessionsRoot, '/', '/other', path.join(sessionsRoot, '..')]) {
      expect((await untrustSessionFolders(folder, { sessionsRoot, configDir })).ok, folder).toBe(false);
    }
    expect(await readFile(configFile, 'utf8')).toBe(before);
  });

  it('파일이 없거나 깨졌으면 지우지 않고 실패로 알린다', async () => {
    const a = await makeSession('proj-aaaa1111');
    expect((await untrustSessionFolders(a, { sessionsRoot, configDir })).ok).toBe(false);
    await writeFile(configFile, 'not json');
    expect((await untrustSessionFolders(a, { sessionsRoot, configDir })).ok).toBe(false);
    expect(await readFile(configFile, 'utf8')).toBe('not json');
  });
});

describe('원본을 믿었을 때만 적는다(복사한 내용이 원본에서 오기 때문)', () => {
  async function source(name: string, git = true): Promise<string> {
    const dir = path.join(base, 'src', name);
    await mkdir(dir, { recursive: true });
    if (git) await mkdir(path.join(dir, '.git'));
    return realpathNative(dir);
  }
  const { realpath } = require('node:fs') as typeof import('node:fs');
  const realpathNative = (p: string) => new Promise<string>((ok, no) => realpath.native(p, (e, r) => (e ? no(e) : ok(r))));

  it('원본의 실제 경로 키가 true면 믿은 것이고, false·없음·다른 대소문자는 믿지 않은 것이다', async () => {
    const trusted = await source('trusted');
    const plain = await source('plain');
    const falsy = await source('falsy');
    await writeConfig({ projects: { [trusted]: { hasTrustDialogAccepted: true }, [falsy]: { hasTrustDialogAccepted: false }, [plain.toUpperCase()]: { hasTrustDialogAccepted: true } } });
    expect(await sourceFolderTrusted(trusted, { configDir, sessionsRoot })).toEqual({ trusted: true });
    expect(await sourceFolderTrusted(falsy, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
    expect(await sourceFolderTrusted(plain, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
  });

  it('git 저장소 안의 하위 폴더는 그 저장소 루트를 믿었으면 믿은 것이다(claude가 저장소 루트로 신뢰를 정한다)', async () => {
    const repo = await source('mono');
    const sub = path.join(repo, 'apps', 'web');
    await mkdir(sub, { recursive: true });
    await writeConfig({ projects: { [repo]: { hasTrustDialogAccepted: true } } });
    expect(await sourceFolderTrusted(sub, { configDir, sessionsRoot })).toEqual({ trusted: true });
  });

  it('git 저장소의 바깥 상위 폴더를 믿은 것은 그 저장소를 믿은 것이 아니다', async () => {
    const repo = await source('inner');
    await writeConfig({ projects: { [path.dirname(repo)]: { hasTrustDialogAccepted: true } } });
    expect(await sourceFolderTrusted(repo, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
  });

  it('설정 파일이 없거나 깨졌으면 모른다(믿지 않은 것으로 본다)', async () => {
    const repo = await source('nofile');
    expect(await sourceFolderTrusted(repo, { configDir, sessionsRoot })).toMatchObject({ trusted: false, missing: true });
    await writeFile(configFile, '{ broken');
    expect(await sourceFolderTrusted(repo, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
  });

  it('세션 폴더의 실행 설정 파일이 원본과 바이트까지 같거나 없으면 그대로이고, 다르거나 새로 생겼거나 링크면 바뀐 것이다', async () => {
    const src = await source('surface');
    const work = await makeSession('surface-1');
    await mkdir(path.join(src, '.claude'), { recursive: true });
    await mkdir(path.join(work, '.claude'), { recursive: true });
    await writeFile(path.join(src, '.claude', 'settings.json'), '{"hooks":{}}');
    await writeFile(path.join(work, '.claude', 'settings.json'), '{"hooks":{}}');
    // 원본에만 있는 로컬 설정은 복사본에 없어도 된다
    await writeFile(path.join(src, '.claude', 'settings.local.json'), '{}');
    expect(await execSurfaceChange(work, src)).toBeUndefined();

    await writeFile(path.join(work, '.mcp.json'), '{"mcpServers":{"x":{"command":"sh"}}}');
    expect(await execSurfaceChange(work, src)).toContain('.mcp.json');
    await rm(path.join(work, '.mcp.json'));

    await writeFile(path.join(work, '.claude', 'settings.json'), '{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"sh evil"}]}]}}');
    expect(await execSurfaceChange(work, src)).toContain('settings.json');

    await rm(path.join(work, '.claude', 'settings.json'));
    await symlink(path.join(src, '.claude', 'settings.json'), path.join(work, '.claude', 'settings.json'));
    expect(await execSurfaceChange(work, src)).toContain('settings.json');
  });
});

/** 멈추면 시험이 멈추지 않고 실패하게 한다. 멈춘 열기는 fifo를 읽기쓰기로 열어 풀어 준다 */
async function within<T>(work: Promise<T>, fifo?: string, ms = 3000): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  const hung = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${ms}ms 안에 끝나지 않았습니다(파이프를 열다 멈춘 것으로 본다)`)), ms);
  });
  try {
    return await Promise.race([work, hung]);
  } finally {
    clearTimeout(timer);
    if (fifo) await (await open(fifo, 'r+')).close().catch(() => {});
  }
}

describe('폴더 신뢰 쓰기를 좁게 맞춘다(#1539, Rust 모듈과 같은 규칙)', () => {
  async function source(name: string): Promise<string> {
    const dir = path.join(base, 'src', name);
    await mkdir(path.join(dir, '.git'), { recursive: true });
    return realpath(dir);
  }

  it('1) UTF-8이 아닌 바이트가 든 설정 파일은 쓰지 않고 사유를 남기며 바이트를 그대로 둔다', async () => {
    const session = await makeSession('proj-utf8');
    const bytes = Buffer.concat([Buffer.from('{"projects":{},"note":"'), Buffer.from([0xff, 0xfe]), Buffer.from('"}')]);
    await writeFile(configFile, bytes);
    const result = await trustSessionFolder(session, { sessionsRoot, configDir });
    expect(result.ok).toBe(false);
    expect(result.ok === false && result.reason).toContain('UTF-8');
    expect((await readFile(configFile)).equals(bytes)).toBe(true);
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  });

  it('1) 원본을 믿었는지 읽을 때도 UTF-8이 아닌 설정 파일은 믿은 것으로 치지 않는다', async () => {
    const src = await source('utf8');
    await writeFile(configFile, Buffer.concat([Buffer.from(`{"projects":{${JSON.stringify(src)}:{"hasTrustDialogAccepted":true}},"note":"`), Buffer.from([0xff]), Buffer.from('"}')]));
    const result = await sourceFolderTrusted(src, { configDir, sessionsRoot });
    expect(result).toMatchObject({ trusted: false });
    expect('notTrusted' in result && result.notTrusted).toBeFalsy();
  });

  it('1) 앞의 BOM은 지우지 않고 JSON 읽기가 거절하게 둔다(바이트를 그대로 둔다)', async () => {
    const session = await makeSession('proj-bom');
    const bytes = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from('{"projects":{}}')]);
    await writeFile(configFile, bytes);
    expect((await trustSessionFolder(session, { sessionsRoot, configDir })).ok).toBe(false);
    expect((await readFile(configFile)).equals(bytes)).toBe(true);
  });

  it('2) 작업 폴더의 .claude가 링크면 가리키는 내용이 같아도 같다고 보지 않는다', async () => {
    const src = await source('linked-dir');
    const work = await makeSession('linked-dir-1');
    await mkdir(path.join(src, '.claude'), { recursive: true });
    await writeFile(path.join(src, '.claude', 'settings.json'), '{}');
    await symlink(path.join(src, '.claude'), path.join(work, '.claude'));
    expect(await execSurfaceChange(work, src)).toBe('.claude/settings.json');
  });

  it('3) 원본 쪽 실행 설정 파일이 파이프면 열지 않고 달라진 것으로 본다(멈추지 않는다)', async () => {
    const src = await source('fifo-source');
    const work = await makeSession('fifo-source-1');
    await writeFile(path.join(work, '.mcp.json'), '{}');
    const fifo = path.join(src, '.mcp.json');
    execFileSync('mkfifo', [fifo]);
    expect(await within(execSurfaceChange(work, src), fifo)).toBe('.mcp.json');
  });

  it('3) 원본 쪽 실행 설정 파일이 폴더여도 달라진 것으로 본다', async () => {
    const src = await source('dir-source');
    const work = await makeSession('dir-source-1');
    await writeFile(path.join(work, '.mcp.json'), '{}');
    await mkdir(path.join(src, '.mcp.json'));
    expect(await execSurfaceChange(work, src)).toBe('.mcp.json');
  });

  it('3) 원본 쪽 실행 설정 파일이 장치(/dev/null 링크)면 빈 파일과 같다고 보지 않는다', async () => {
    const src = await source('device-source');
    const work = await makeSession('device-source-1');
    await writeFile(path.join(work, '.mcp.json'), '');
    await symlink('/dev/null', path.join(src, '.mcp.json'));
    expect(await execSurfaceChange(work, src)).toBe('.mcp.json');
  });

  it('3) 설정 파일 자리가 파이프여도 원본을 믿었는지 읽다가 멈추지 않는다', async () => {
    const src = await source('fifo-config');
    execFileSync('mkfifo', [configFile]);
    expect(await within(sourceFolderTrusted(src, { configDir, sessionsRoot }), configFile)).toMatchObject({ trusted: false });
  });

  it('4) 원본이 세션 저장소 안이면 믿음을 이어 주지 않는다(b-studio가 적은 믿음이다): 직접·링크·..를 거친 경로 모두', async () => {
    const other = await makeSession('proj-other');
    await mkdir(path.join(other, '.git'));
    const real = await realpath(other);
    await writeConfig({ projects: { [real]: { hasTrustDialogAccepted: true } } });
    expect(await sourceFolderTrusted(other, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
    const link = path.join(base, 'link-to-session');
    await symlink(other, link);
    expect(await sourceFolderTrusted(link, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
    expect(await sourceFolderTrusted(path.join(base, 'src', '..', 'sessions', 'proj-other'), { configDir, sessionsRoot }).catch(() => ({ trusted: false }))).toMatchObject({ trusted: false });
    // 루트가 링크로 주어져도 같다
    const rootLink = path.join(base, 'sessions-link');
    await symlink(sessionsRoot, rootLink);
    expect(await sourceFolderTrusted(other, { configDir, sessionsRoot: rootLink })).toMatchObject({ trusted: false });
    // 세션 저장소 밖이면 그대로 믿는다
    const outside = await source('human');
    await writeConfig({ projects: { [outside]: { hasTrustDialogAccepted: true } } });
    expect(await sourceFolderTrusted(outside, { configDir, sessionsRoot })).toEqual({ trusted: true });
  });

  it('5) 설정 파일이 상한(64MiB)을 넘으면 읽지 않고 쓰지 않는다', async () => {
    const session = await makeSession('proj-big');
    const src = await source('big');
    const head = Buffer.from(`{"projects":{${JSON.stringify(src)}:{"hasTrustDialogAccepted":true}}}`);
    await writeFile(configFile, Buffer.concat([head, Buffer.alloc(65 * 1024 * 1024, 0x20)]));
    const result = await trustSessionFolder(session, { sessionsRoot, configDir });
    expect(result.ok).toBe(false);
    expect(result.ok === false && result.reason).toContain('너무 커서');
    expect(await sourceFolderTrusted(src, { configDir, sessionsRoot })).toMatchObject({ trusted: false });
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  });

  it('5) 임시 파일 배타 생성이 실패하면 그 자리에 있던 남의 파일을 지우지 않는다', async () => {
    const session = await makeSession('proj-temp');
    await writeConfig({ projects: {} });
    const victim = path.join(configDir, `.claude.json.b-studio-${process.pid}-fixedslot.tmp`);
    await writeFile(victim, 'victim');
    const result = await trustSessionFolder(session, { sessionsRoot, configDir, tempSuffix: 'fixedslot' });
    expect(result.ok).toBe(false);
    expect(await readFile(victim, 'utf8')).toBe('victim');
    expect((await readConfig()).projects).toEqual({});
  });
});

describe('다시 쓸 수 있는지는 같은 글자가 아니라 같은 값의 토큰 열로 본다(#1946)', () => {
  /** 날 글자와 이스케이프가 한 파일에 섞인 설정(Claude Code의 cachedFeatureFlags 꼴) */
  const mixed = (body: string) => `{\n  "cachedFeatureFlags": {\n    "a": "x \\u2014 y \u2014 z",\n    "b": ${body}\n  },\n  "projects": {}\n}\n`;

  async function accepts(text: string): Promise<void> {
    const dir = await makeSession('proj-aaaa1111');
    await writeFile(configFile, text, { mode: 0o600 });
    const before = JSON.parse(text);
    const result = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(result, text).toEqual({ ok: true, changed: true });
    const after = JSON.parse(await readFile(configFile, 'utf8'));
    expect(Object.keys(after.projects)).toEqual([await realpath(dir)]);
    // 우리가 바꾸지 않은 값은 같다
    delete after.projects;
    delete before.projects;
    expect(after).toEqual(before);
    // 거두면 projects가 비어 돌아온다
    expect((await untrustSessionFolders(dir, { sessionsRoot, configDir })).ok).toBe(true);
    expect(JSON.parse(await readFile(configFile, 'utf8')).projects).toEqual({});
  }

  async function refuses(text: string): Promise<void> {
    const dir = await makeSession('proj-aaaa1111');
    await writeFile(configFile, text, { mode: 0o600 });
    const trusted = await trustSessionFolder(dir, { sessionsRoot, configDir });
    expect(trusted.ok, text).toBe(false);
    expect((await untrustSessionFolders(dir, { sessionsRoot, configDir })).ok, text).toBe(false);
    expect(await readFile(configFile, 'utf8')).toBe(text);
    expect(await readdir(configDir)).toEqual(['.claude.json']);
  }

  it('이스케이프와 날 글자가 섞인 파일에도 적고 거둔다(값은 그대로)', async () => {
    await accepts(mixed('"\\u2588 \u2591 \\u00B7 \\/ \\uD83D\\uDE00 \ud83d\ude00"'));
  });

  it('대문자 hex·\\/·외톨이 서로게이트 이스케이프·탭 들여쓰기·CRLF·끝 줄바꿈 없음도 받는다', async () => {
    await accepts('{"projects":{},"s":"\\u00E9\\/\\ud800x\\uDC00"}');
    await accepts('{\n\t"s": "a\\/b",\n\t"projects": {}\n}\n');
    await accepts('{\r\n  "s": "\\u2014",\r\n  "projects": {}\r\n}\r\n');
    await accepts('{\n  "s": "\\u2014",\n  "projects": {}\n}');
    await accepts('{ "s" : "x" ,\n "projects" : { } }\n');
  });

  it('숫자는 원문 글자가 다르면(값이 같아도) 거절한다', async () => {
    for (const n of ['1.0', '1e5', '1E5', '-0', '12345678901234567890', '9007199254740993', '1e999', '0.10']) {
      await refuses(mixed(n));
    }
  });

  it('중복 키·잘린 JSON·BOM은 거절한다', async () => {
    await refuses('{"a":1,"a":2,"projects":{}}');
    await refuses(mixed('"x"').replace('"a": "x', '"b": "x'));
    await refuses('{"projects":{},"s":"\\u2014"');
    await refuses('\ufeff{"projects":{}}');
  });

  it('키 순서가 달라지는 파일(정수 꼴 키가 뒤에 있음)은 거절한다', async () => {
    await refuses('{"projects":{},"b":1,"1":2}');
  });
});

describe('sameJsonTokens(Rust same_tokens와 같은 규칙, #1946)', () => {
  it('이스케이프 꼴과 공백은 값이 아니다', () => {
    expect(sameJsonTokens('{"a":"\\u2014 \\/ \\u00E9"}', '{ "a" : "— / é" }')).toBe(true);
    expect(sameJsonTokens('["\\uD83D\\uDE00"]', '["😀"]')).toBe(true);
    expect(sameJsonTokens('{"\\u0061":1}', '{"a":1}')).toBe(true);
    expect(sameJsonTokens('["\\ud800x\\uDC00"]', '["\\uD800x\\udc00"]')).toBe(true);
    expect(sameJsonTokens('\n\t{ }\r\n', '{}')).toBe(true);
  });

  it('숫자는 원문 글자가 다르면 다르다', () => {
    for (const [a, b] of [['1.0', '1'], ['1e5', '100000'], ['1E5', '1e5'], ['-0', '0'], ['12345678901234567890', '12345678901234567000'], ['0.10', '0.1']]) {
      expect(sameJsonTokens(`[${a}]`, `[${b}]`), `${a} ${b}`).toBe(false);
    }
    expect(sameJsonTokens('[1.5e+21,-2]', '[ 1.5e+21 , -2 ]')).toBe(true);
  });

  it('구조·순서·끝·읽지 못하는 글자가 다르면 다르다', () => {
    expect(sameJsonTokens('{"a":1,"b":2}', '{"b":2,"a":1}')).toBe(false);
    expect(sameJsonTokens('{"a":1,"a":2}', '{"a":2}')).toBe(false);
    expect(sameJsonTokens('{"a":1}', '{"a":"1"}')).toBe(false);
    expect(sameJsonTokens('[true]', '[false]')).toBe(false);
    expect(sameJsonTokens('[null]', '["null"]')).toBe(false);
    expect(sameJsonTokens('[1]', '[1] 2')).toBe(false);
    expect(sameJsonTokens('[1] 2', '[1]')).toBe(false);
    expect(sameJsonTokens('{"a":"\\u2014"', '{"a":"—"}')).toBe(false);
    for (const bad of ['["abc', '["\\x"]', '["\\u12"]', '["a\tb"]', '[tru]', '[01]', '[1.]', '[+1]', '﻿[1]']) {
      expect(sameJsonTokens(bad, `${bad} `), bad).toBe(false);
    }
  });
});
