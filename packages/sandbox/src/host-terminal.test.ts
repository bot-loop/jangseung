import { STARTUP_CHECK_NAME } from './startup-check';
import { execFile, execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, readlink, realpath, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AGENT_HOOK_SCRIPT, AGENT_NOTIFICATION_MATCHER, agentGatewayFiles, applyPatchPaths, CODEX_HOOK_SCRIPT, CODEX_HOOK_SCRIPT_NAME, GATEWAY_FILE_NAME, HOOK_SCRIPT_NAME } from './docker/agent-terminal';
import { COMMAND_CODE_MOD } from './commandcode-mod';
import { openCodeConfigContent } from './opencode-config';
import { OPENCODE_PLUGIN } from './opencode-plugin';
import { SandboxError } from './errors';
import { native } from './native';
import {
  checkHostGatewayConfig,
  CLI_MODEL_ENV,
  cliModelArg,
  codexGatewayArgs,
  expectedHostGatewayFiles,
  FIRST_PROMPT_ENV,
  firstPromptArg,
  findHostCli,
  findUnhookedCli,
  findUnhookedCliByArgv,
  hostCommandCodeWrapper,
  hostOpenCodeWrapper,
  hookedLaunch,
  processEnv,
  hostBashRc,
  hostCliWrapper,
  hostGatewaySettings,
  hostShellLaunch,
  hostTerminalCommand,
  hostTerminalEnv,
  hostZshFiles,
  HOST_TERMINAL_COMMAND,
  listProcesses,
  openHostTerminal,
  probeHostGateway,
  removeHostGatewayConfig,
  RESUME_CONVERSATION_ENV,
  resumeConversationArg,
  shellQuote,
  STATUSLINE_FILE,
  userStatusLineCommand,
  writeHostGatewayConfig,
  type HostCli,
  type HostPty,
} from './host-terminal';

/**
 * 이 컴퓨터에서 세션 터미널을 여는 길(ADR-173). 진짜 claude도 PTY도 도커도 부르지 않는다 —
 * 임시 폴더와 가짜 spawnPty, 테스트 안에서 띄운 로컬 HTTP 서버, 그리고 진짜 bash·zsh만 쓴다.
 */

const dirs: string[] = [];
const servers: Server[] = [];
afterEach(async () => {
  for (const server of servers.splice(0)) if (server.listening) await new Promise<void>((resolve) => server.close(() => resolve()));
  await Promise.all(dirs.splice(0).map((dir) => rm(dir, { recursive: true, force: true })));
});

async function tempDir(prefix: string): Promise<string> {
  const dir = await mkdtemp(path.join(tmpdir(), prefix));
  dirs.push(dir);
  return dir;
}

const address = { hookUrl: 'http://127.0.0.1:41234', hookToken: 'hook-token', telemetryToken: 'telemetry-token', mcpUrl: 'http://127.0.0.1:41235/mcp', mcpToken: 'mcp-token' };
const cli = { kind: 'claude' as const, cliPath: '/usr/local/bin/claude', nodePath: '/usr/local/bin/node' };
const GATEWAY_FILES = ['settings.json', 'mcp.json', HOOK_SCRIPT_NAME, GATEWAY_FILE_NAME, path.join('bin', 'claude'), path.join('shell', 'bashrc'), path.join('shell', 'zsh', '.zshenv'), path.join('shell', 'zsh', '.zprofile'), path.join('shell', 'zsh', '.zshrc'), path.join('shell', 'zsh', '.zlogin')];

const exists = (file: string): Promise<boolean> => stat(file).then(() => true, () => false);
const modeOf = async (file: string): Promise<number> => (await stat(file)).mode & 0o777;

/** 링크를 따라가지 않고 폴더 나무를 [경로, 종류:내용]으로 적는다(지우기가 너머를 건드렸는지 보려고) */
async function treeOf(dir: string, prefix = ''): Promise<Array<[string, string]>> {
  const out: Array<[string, string]> = [];
  for (const name of (await readdir(dir)).sort()) {
    const target = path.join(dir, name);
    const relative = prefix ? `${prefix}/${name}` : name;
    const info = await lstat(target);
    if (info.isSymbolicLink()) {
      out.push([relative, `link:${await readlink(target)}`]);
    } else if (info.isDirectory()) {
      out.push([relative, 'dir']);
      out.push(...(await treeOf(target, relative)));
    } else {
      out.push([relative, `file:${await readFile(target, 'utf8')}`]);
    }
  }
  return out;
}

/** 감싸개 자리를 채우는 가짜. `WRAPPED <인자>`를 찍는다 */
async function writeShellGateway(dir: string): Promise<void> {
  await mkdir(path.join(dir, 'bin'), { recursive: true });
  // 둘째 줄: CLI까지 첫 요청 환경 변수(#836)와 셸 변수가 내려왔는지
  await writeFile(path.join(dir, 'bin', 'claude'), '#!/bin/sh\nprintf \'%s\\n\' "WRAPPED $*" "CHILD-ENV ${JANGSEUNG_FIRST_PROMPT-none} ${JANGSEUNG_FIRST_PROMPT_VALUE-none}" "MODEL-ENV ${JANGSEUNG_CLI_MODEL-none} ${JANGSEUNG_CLI_MODEL_VALUE-none}"\n');
  await chmod(path.join(dir, 'bin', 'claude'), 0o700);
  await mkdir(path.join(dir, 'shell', 'zsh'), { recursive: true });
  for (const [name, content] of Object.entries(hostZshFiles(dir))) await writeFile(path.join(dir, 'shell', 'zsh', name), content);
  await writeFile(path.join(dir, 'shell', 'bashrc'), hostBashRc(dir));
}

/** 사용자의 PATH 앞에 놓을 가짜 claude. `UNWRAPPED`를 찍는다 */
async function writeFakeClaude(home: string): Promise<string> {
  const bin = path.join(home, 'fakebin');
  await mkdir(bin, { recursive: true });
  await writeFile(path.join(bin, 'claude'), '#!/bin/sh\nprintf \'%s\\n\' "UNWRAPPED $*" "CHILD-ENV ${JANGSEUNG_FIRST_PROMPT-none} ${JANGSEUNG_FIRST_PROMPT_VALUE-none}" "MODEL-ENV ${JANGSEUNG_CLI_MODEL-none} ${JANGSEUNG_CLI_MODEL_VALUE-none}"\n');
  await chmod(path.join(bin, 'claude'), 0o755);
  return bin;
}

describe('hostTerminalEnv', () => {
  it('스튜디오 프로세스의 표식·비밀·패키지 관리자 환경은 넘기지 않는다', () => {
    const env = hostTerminalEnv('/gateway', {
      PATH: '/repo/node_modules/.bin:/usr/bin',
      HOME: '/home/kim',
      LANG: 'ko_KR.UTF-8',
      LC_ALL: 'C',
      XDG_CONFIG_HOME: '/home/kim/.config',
      SSH_AUTH_SOCK: '/tmp/ssh',
      CLAUDECODE: '1',
      CLAUDE_CODE_SESSION_ID: 's',
      CLAUDE_CODE_MESSAGING_TOKEN: 't',
      NODE_ENV: 'development',
      npm_config_user_agent: 'pnpm',
      GH_TOKEN: 'secret',
      JANGSEUNG_SECRET: 'secret',
    });
    for (const key of ['CLAUDECODE', 'CLAUDE_CODE_SESSION_ID', 'CLAUDE_CODE_MESSAGING_TOKEN', 'NODE_ENV', 'npm_config_user_agent', 'GH_TOKEN', 'JANGSEUNG_SECRET']) {
      expect(env[key], key).toBeUndefined();
    }
    expect(env.HOME).toBe('/home/kim');
    expect(env.LANG).toBe('ko_KR.UTF-8');
    expect(env.LC_ALL).toBe('C');
    expect(env.XDG_CONFIG_HOME).toBe('/home/kim/.config');
    expect(env.SSH_AUTH_SOCK).toBe('/tmp/ssh');
  });

  it('PATH는 감싸개 폴더가 맨 앞이고, 스튜디오 프로세스의 PATH 항목은 넘기지 않는다', () => {
    const env = hostTerminalEnv('/gateway', { PATH: '/repo/node_modules/.bin:/usr/bin:/bin' });
    const parts = env.PATH!.split(path.delimiter);
    expect(parts[0]).toBe(path.join('/gateway', 'bin'));
    expect(parts).not.toContain('/repo/node_modules/.bin');
    // 관문 폴더가 없으면 감싸개 폴더 없이 기본 자리만
    expect(hostTerminalEnv(undefined, { PATH: '/repo/node_modules/.bin' }).PATH).toBe(['/usr/local/bin', '/usr/bin', '/bin', '/usr/sbin', '/sbin'].join(path.delimiter));
  });

  it('JANGSEUNG_TERMINAL_ENV에 적은 이름만 더 넘기고, 틀린 이름은 던진다', () => {
    const env = hostTerminalEnv(undefined, { JANGSEUNG_TERMINAL_ENV: 'HTTPS_PROXY, AWS_PROFILE', HTTPS_PROXY: 'http://p', AWS_PROFILE: 'dev', OTHER: 'x' });
    expect(env.HTTPS_PROXY).toBe('http://p');
    expect(env.AWS_PROFILE).toBe('dev');
    expect(env.OTHER).toBeUndefined();
    // 값이 없는 이름은 조용히 건너뛴다
    expect(hostTerminalEnv(undefined, { JANGSEUNG_TERMINAL_ENV: 'MISSING' }).MISSING).toBeUndefined();
    expect(() => hostTerminalEnv(undefined, { JANGSEUNG_TERMINAL_ENV: 'A-B' })).toThrow(SandboxError);
    expect(() => hostTerminalEnv(undefined, { JANGSEUNG_TERMINAL_ENV: 'JANGSEUNG_TOKEN' })).toThrow(SandboxError);
    // 막는 검사(이름 바꾸기 6단계): 새 접두사와 옛 접두사 모두 거절하고, 옛 이름의 설정(B_STUDIO_TERMINAL_ENV)도 읽는다
    expect(() => hostTerminalEnv(undefined, { JANGSEUNG_TERMINAL_ENV: 'B_STUDIO_TOKEN', B_STUDIO_TOKEN: 'secret' })).toThrow(SandboxError);
    expect(() => hostTerminalEnv(undefined, { B_STUDIO_TERMINAL_ENV: 'JANGSEUNG_TOKEN', JANGSEUNG_TOKEN: 'secret' })).toThrow(SandboxError);
    expect(() => hostTerminalEnv(undefined, { B_STUDIO_TERMINAL_ENV: 'B_STUDIO_TOKEN', B_STUDIO_TOKEN: 'secret' })).toThrow(SandboxError);
    expect(hostTerminalEnv(undefined, { B_STUDIO_TERMINAL_ENV: 'HTTPS_PROXY', HTTPS_PROXY: 'http://p' }).HTTPS_PROXY).toBe('http://p');
    const noLeak = hostTerminalEnv(undefined, { JANGSEUNG_AUTH_SECRET: 'a', B_STUDIO_AUTH_SECRET: 'b', JANGSEUNG_TERMINAL_ENV: 'HTTPS_PROXY', B_STUDIO_TERMINAL_ENV: 'X', HTTPS_PROXY: 'p' });
    expect(Object.keys(noLeak).filter((key) => key.startsWith('JANGSEUNG_') || key.startsWith('B_STUDIO_'))).toEqual([]);
    expect(() => hostTerminalEnv(undefined, { JANGSEUNG_TERMINAL_ENV: 'BAD NAME' })).toThrow(SandboxError);
  });
});

describe('hostTerminalEnv: CLI 자동 업데이트(#1898)', () => {
  it('터미널의 CLI는 세션 도중 스스로 업데이트하지 않는다: 업데이트가 띄운 자식 claude를 감시가 훅 없는 CLI로 본다', () => {
    expect(hostTerminalEnv('/gateway', { HOME: '/h' }).DISABLE_AUTOUPDATER).toBe('1');
    expect(hostTerminalEnv(undefined, { HOME: '/h' }).DISABLE_AUTOUPDATER).toBe('1');
    // 넘길 이름으로 적고 다른 값을 줘도 우리 값이 이긴다
    expect(hostTerminalEnv('/gateway', { JANGSEUNG_TERMINAL_ENV: 'DISABLE_AUTOUPDATER', DISABLE_AUTOUPDATER: '0' }).DISABLE_AUTOUPDATER).toBe('1');
  });
});

describe('shellQuote', () => {
  it('빈칸과 작은따옴표가 든 경로도 한 덩어리로 만든다', () => {
    expect(shellQuote('/a b/c')).toBe("'/a b/c'");
    expect(shellQuote("a b'c")).toBe("'a b'\\''c'");
  });
});

describe('hostShellLaunch', () => {
  it('zsh면 로그인·대화형으로 띄우고 ZDOTDIR을 관문 폴더로 바꾼다', () => {
    const launch = hostShellLaunch('/gateway', { SHELL: '/bin/zsh', HOME: '/home/kim' });
    expect(launch.file).toBe('/bin/zsh');
    expect(launch.args).toEqual(['-l', '-i']);
    expect(launch.env).toEqual({ ZDOTDIR: path.join('/gateway', 'shell', 'zsh'), JANGSEUNG_USER_ZDOTDIR: '/home/kim' });
  });

  it('사용자가 ZDOTDIR을 두었으면 그 값을 기억한다', () => {
    expect(hostShellLaunch('/gateway', { SHELL: '/bin/zsh', ZDOTDIR: '/home/kim/.config/zsh' }).env.JANGSEUNG_USER_ZDOTDIR).toBe('/home/kim/.config/zsh');
  });

  it('bash면 --rcfile로 우리 bashrc를 읽힌다', () => {
    const launch = hostShellLaunch('/gateway', { SHELL: '/usr/bin/bash' });
    expect(launch.file).toBe('/usr/bin/bash');
    expect(launch.args).toEqual(['--rcfile', path.join('/gateway', 'shell', 'bashrc'), '-i']);
    expect(launch.env).toEqual({});
  });

  it('그 밖의 셸(fish)은 /bin/sh로 대체 명령을 돌리고 감싸개 절대 경로를 알린다', () => {
    const launch = hostShellLaunch('/gateway', { SHELL: '/usr/bin/fish' });
    expect(launch.file).toBe('/bin/sh');
    expect(launch.args[0]).toBe('-c');
    expect(launch.args[1]).toContain(shellQuote(path.join('/gateway', 'bin', 'claude')));
    expect(launch.args[1]).toContain('검증이 붙지 않을 수 있습니다');
    expect(launch.env).toEqual({});
  });

  it('SHELL이 없으면 /bin/sh로 본다', () => {
    const launch = hostShellLaunch('/gateway', {});
    expect(launch.file).toBe('/bin/sh');
    expect(launch.args[0]).toBe('-c');
  });

  it('관문 폴더가 없으면 지금의 sh 명령 그대로 돈다', () => {
    expect(hostShellLaunch(undefined, { SHELL: '/bin/zsh' })).toEqual({ file: '/bin/sh', args: ['-c', HOST_TERMINAL_COMMAND], env: {} });
  });
});

describe('한도를 기다리기로 한 관문 설정(ADR-385)', () => {
  it('켰을 때만 한도 알림을 더 받고, 그 밖의 글자는 같다', () => {
    const cli = { kind: 'claude', cliPath: '/usr/local/bin/claude', nodePath: '/n/bin/node' } as const;
    const written = () => [expectedHostGatewayFiles(address, '/gateway', cli)['settings.json']!.content, JSON.stringify(hostGatewaySettings(address, '/gateway', '/n/bin/node')), agentGatewayFiles(address)['managed-settings.json']!];
    const before = written();
    vi.stubEnv('JANGSEUNG_TERMINAL_LIMIT_WAIT', '0');
    expect(written()).toEqual(before);
    vi.stubEnv('JANGSEUNG_TERMINAL_LIMIT_WAIT', '1');
    const quota = '|quota_auto_resume_fired|quota_auto_resume_stale|quota_auto_resume_disabled';
    const after = written();
    vi.unstubAllEnvs();
    expect(after).toEqual(before.map((text) => text.replace(AGENT_NOTIFICATION_MATCHER, `${AGENT_NOTIFICATION_MATCHER}${quota}`)));
    expect(after).not.toEqual(before);
  });
});

describe('hostGatewaySettings', () => {
  it('훅이 꺼지지 않게 disableAllHooks를 false로 정하고, 훅 명령이 이 node와 관문 폴더의 스크립트를 가리킨다', () => {
    const settings = hostGatewaySettings(address, '/gateway', '/n/bin/node');
    expect(settings.disableAllHooks).toBe(false);
    const sessionStart = (settings.hooks as Record<string, Array<{ hooks: Array<{ command: string }> }>>).SessionStart![0]!.hooks[0]!.command;
    expect(sessionStart).toContain("'/n/bin/node'");
    expect(sessionStart).toContain(`'${path.join('/gateway', HOOK_SCRIPT_NAME)}'`);
    expect(sessionStart).toContain('session-start');
    // B7: 사람을 기다리는 창에서 오는 알림 훅도 같은 관문 스크립트로 건다(관문 파일 기대값도 이 설정을 그대로 담는다)
    const hooks = settings.hooks as Record<string, Array<{ matcher?: string; hooks: Array<{ command: string }> }>>;
    expect(hooks.Notification![0]!.matcher).toBe(AGENT_NOTIFICATION_MATCHER);
    const notification = hooks.Notification![0]!.hooks[0]!.command;
    expect(notification).toContain(`'${path.join('/gateway', HOOK_SCRIPT_NAME)}'`);
    expect(notification).toContain('notification');
    // 이 컴퓨터 방식도 컨테이너 방식과 같은 설정을 쓴다: API 오류로 턴이 끝났을 때 오는 훅이 같은 관문 스크립트를 부른다(#1284)
    const stopFailure = hooks.StopFailure![0]!.hooks[0]!.command;
    expect(stopFailure).toContain(`'${path.join('/gateway', HOOK_SCRIPT_NAME)}'`);
    expect(stopFailure.endsWith(' stop-failure')).toBe(true);
    expect(expectedHostGatewayFiles(address, '/gateway', { kind: 'claude', cliPath: '/usr/local/bin/claude', nodePath: '/n/bin/node' })['settings.json']!.content).toContain(`"${AGENT_NOTIFICATION_MATCHER}"`);
    // 텔레메트리 env는 같은 관문 주소로 보내되 관측 토큰을 싣는다(#1887). CLI가 이 env를 셸 도구에 물려주므로 훅 토큰은 설정 파일 어디에도 없다
    expect(JSON.stringify(settings)).not.toContain(address.hookToken);
    expect(settings.env).toEqual({
      CLAUDE_CODE_ENABLE_TELEMETRY: '1',
      OTEL_LOGS_EXPORTER: 'otlp',
      OTEL_METRICS_EXPORTER: 'none',
      OTEL_EXPORTER_OTLP_LOGS_PROTOCOL: 'http/json',
      OTEL_EXPORTER_OTLP_LOGS_ENDPOINT: `${address.hookUrl}/v1/logs`,
      OTEL_EXPORTER_OTLP_LOGS_HEADERS: `Authorization=Bearer ${address.telemetryToken}`,
      OTEL_LOGS_EXPORT_INTERVAL: '1000',
    });
    expect(expectedHostGatewayFiles(address, '/gateway', { kind: 'claude', cliPath: '/usr/local/bin/claude', nodePath: '/n/bin/node' })['settings.json']!.content).not.toContain(address.hookToken);
  });
});

describe('writeHostGatewayConfig', () => {
  it('파일 열 개를 쓰고 권한을 좁히며, 감싸개가 그 폴더의 설정을 가리킨다. 두 번 불러도 같은 결과다', async () => {
    const root = await tempDir('b-studio-host-gateway-');
    const dir = await writeHostGatewayConfig('studio-orders-abc', address, cli, root);
    const files = {
      settings: path.join(dir, 'settings.json'),
      mcp: path.join(dir, 'mcp.json'),
      hook: path.join(dir, HOOK_SCRIPT_NAME),
      gateway: path.join(dir, GATEWAY_FILE_NAME),
      wrapper: path.join(dir, 'bin', 'claude'),
      bashrc: path.join(dir, 'shell', 'bashrc'),
    };
    for (const name of GATEWAY_FILES) expect(await exists(path.join(dir, name)), name).toBe(true);
    for (const file of Object.values(files)) expect(await exists(file)).toBe(true);

    // 토큰이 든 설정·주소와 셸 시작 파일은 600, 감싸개만 700
    expect(await modeOf(files.settings)).toBe(0o600);
    expect(await modeOf(files.gateway)).toBe(0o600);
    expect(await modeOf(files.mcp)).toBe(0o600);
    expect(await modeOf(files.hook)).toBe(0o600);
    expect(await modeOf(files.bashrc)).toBe(0o600);
    for (const name of ['.zshenv', '.zprofile', '.zshrc', '.zlogin']) expect(await modeOf(path.join(dir, 'shell', 'zsh', name))).toBe(0o600);
    expect(await modeOf(files.wrapper)).toBe(0o700);
    // 폴더 셋도 700
    expect(await modeOf(path.join(dir, 'bin'))).toBe(0o700);
    expect(await modeOf(path.join(dir, 'shell'))).toBe(0o700);
    expect(await modeOf(path.join(dir, 'shell', 'zsh'))).toBe(0o700);

    const wrapper = await readFile(files.wrapper, 'utf8');
    expect(wrapper).toContain(`--settings '${files.settings}'`);
    expect(wrapper).toContain(`--mcp-config '${files.mcp}'`);
    expect(wrapper).toContain('"$@"');
    expect(wrapper).toContain(shellQuote(cli.cliPath));
    // .zshrc의 claude 함수(별칭을 지우고 함수로 정의)와 .zlogin의 첫 실행이 감싸개를 가리킨다
    expect(await readFile(path.join(dir, 'shell', 'zsh', '.zshrc'), 'utf8')).toContain(`unalias claude 2>/dev/null\nfunction claude { ${shellQuote(path.join(dir, 'bin', 'claude'))} "$@"; }`);
    expect(await readFile(path.join(dir, 'shell', 'zsh', '.zlogin'), 'utf8')).toContain('JANGSEUNG_TERMINAL_STARTED');

    // 주소 파일의 URL이 준 주소 그대로다
    expect(JSON.parse(await readFile(files.gateway, 'utf8'))).toEqual({ url: address.hookUrl, token: address.hookToken });

    // 두 번 불러도 같은 폴더를 돌려주고 내용이 바뀌지 않는다
    expect(await writeHostGatewayConfig('studio-orders-abc', address, cli, root)).toBe(dir);
    expect(await readFile(files.wrapper, 'utf8')).toBe(wrapper);
  });

  it('세션마다 폴더가 다르다', async () => {
    const root = await tempDir('b-studio-host-gateway-');
    expect(await writeHostGatewayConfig('studio-orders-abc', address, cli, root)).not.toBe(await writeHostGatewayConfig('studio-orders-def', address, cli, root));
  });

  it('부를 때마다 모든 파일과 폴더의 권한을 다시 조인다(내용은 그대로)', async () => {
    const root = await tempDir('b-studio-host-chmod-');
    const dir = await writeHostGatewayConfig('studio-orders-abc', address, cli, root);
    const gateway = path.join(dir, GATEWAY_FILE_NAME);
    const wrapper = path.join(dir, 'bin', 'claude');
    const zshrc = path.join(dir, 'shell', 'zsh', '.zshrc');
    const bin = path.join(dir, 'bin');
    const shell = path.join(dir, 'shell');
    const zsh = path.join(dir, 'shell', 'zsh');
    // 누가 권한을 넓혀 놓았다(주소 파일에는 토큰이 있다)
    await chmod(gateway, 0o644);
    await chmod(zshrc, 0o644);
    await chmod(wrapper, 0o755);
    await chmod(bin, 0o755);
    await chmod(shell, 0o755);
    await chmod(zsh, 0o755);
    await chmod(dir, 0o755);
    const content = await readFile(gateway, 'utf8');

    await writeHostGatewayConfig('studio-orders-abc', address, cli, root);

    expect(await modeOf(gateway)).toBe(0o600);
    expect(await modeOf(zshrc)).toBe(0o600);
    expect(await modeOf(wrapper)).toBe(0o700);
    expect(await modeOf(bin)).toBe(0o700);
    expect(await modeOf(shell)).toBe(0o700);
    expect(await modeOf(zsh)).toBe(0o700);
    expect(await modeOf(dir)).toBe(0o700);
    expect(await readFile(gateway, 'utf8')).toBe(content);
  });
});

describe('removeHostGatewayConfig', () => {
  it('쓴 파일과 폴더를 지운다. 그 폴더에 다른 파일이 있으면 그 파일과 폴더는 남는다', async () => {
    const root = await tempDir('b-studio-host-remove-');
    const dir = await writeHostGatewayConfig('studio-orders-abc', address, cli, root);
    await removeHostGatewayConfig('studio-orders-abc', root);
    for (const name of GATEWAY_FILES) expect(await exists(path.join(dir, name)), name).toBe(false);
    expect(await exists(dir)).toBe(false);

    const dir2 = await writeHostGatewayConfig('studio-orders-def', address, cli, root);
    await writeFile(path.join(dir2, 'other.txt'), '남겨 둘 것');
    await removeHostGatewayConfig('studio-orders-def', root);
    expect(await readFile(path.join(dir2, 'other.txt'), 'utf8')).toBe('남겨 둘 것');
    expect(await exists(dir2)).toBe(true);
  });

  it('CLI가 끝나 zsh가 관문의 ZDOTDIR에 남긴 .zcompdump 파일도 지워 관문 폴더가 남지 않는다(#1296)', async () => {
    const root = await tempDir('b-studio-host-remove-zcomp-');
    const dir = await writeHostGatewayConfig('studio-orders-zc', address, cli, root);
    // oh-my-zsh와 plain compinit이 쓰는 이름
    await writeFile(path.join(dir, 'shell/zsh/.zcompdump-host-5.9'), 'dump');
    await writeFile(path.join(dir, 'shell/zsh/.zcompdump-host-5.9.zwc'), 'zwc');
    await writeFile(path.join(dir, 'shell/zsh/.zcompdump'), 'dump');
    await removeHostGatewayConfig('studio-orders-zc', root);
    expect(await exists(dir)).toBe(false);
  });

  it('.zcompdump 이름의 링크는 링크만 지우고 그 너머를 건드리지 않으며, 같은 이름의 폴더와 다른 파일은 남긴다(#1296)', async () => {
    const root = await tempDir('b-studio-host-remove-zcomp-link-');
    const outside = await tempDir('b-studio-host-remove-zcomp-out-');
    await writeFile(path.join(outside, 'keep'), '건드리지 마라\n');
    const dir = await writeHostGatewayConfig('studio-orders-zl', address, cli, root);
    const zsh = path.join(dir, 'shell/zsh');
    await symlink(path.join(outside, 'keep'), path.join(zsh, '.zcompdump-link'));
    await mkdir(path.join(zsh, '.zcompdump-dir'));
    await writeFile(path.join(zsh, '.zcompdump-dir/inner'), '폴더 안');
    await writeFile(path.join(zsh, 'notes.txt'), '남겨 둘 것');
    await removeHostGatewayConfig('studio-orders-zl', root);
    expect(await readFile(path.join(outside, 'keep'), 'utf8')).toBe('건드리지 마라\n');
    expect(await exists(path.join(zsh, '.zcompdump-link'))).toBe(false);
    expect(await readFile(path.join(zsh, '.zcompdump-dir/inner'), 'utf8')).toBe('폴더 안');
    expect(await readFile(path.join(zsh, 'notes.txt'), 'utf8')).toBe('남겨 둘 것');
  });

  it('shell/zsh 자체가 링크면 그 너머의 .zcompdump를 지우지 않는다(#1296)', async () => {
    const root = await tempDir('b-studio-host-remove-zcomp-dirlink-');
    const outside = await tempDir('b-studio-host-remove-zcomp-dirout-');
    await writeFile(path.join(outside, '.zcompdump-host-5.9'), '남의 것\n');
    const dir = await writeHostGatewayConfig('studio-orders-zd', address, cli, root);
    await rm(path.join(dir, 'shell/zsh'), { recursive: true, force: true });
    await symlink(outside, path.join(dir, 'shell/zsh'));
    await removeHostGatewayConfig('studio-orders-zd', root);
    expect(await readFile(path.join(outside, '.zcompdump-host-5.9'), 'utf8')).toBe('남의 것\n');
    expect(await exists(dir)).toBe(false);
  });

  it('관문 폴더 자체가 링크면 링크 자리만 지우고 대상 폴더의 나무는 그대로 둔다', async () => {
    const root = await tempDir('b-studio-host-remove-root-link-');
    const outside = await tempDir('b-studio-host-remove-root-out-');
    // 링크 너머에 관문 파일 이름과 같은 파일·폴더를 진짜로 둔다. 변이(링크 확인을 끄는 것)가 있으면 .zcompdump가 지워진다
    await mkdir(path.join(outside, 'bin'), { recursive: true });
    await mkdir(path.join(outside, 'shell', 'zsh'), { recursive: true });
    await writeFile(path.join(outside, 'settings.json'), '남의 설정\n');
    await writeFile(path.join(outside, 'mcp.json'), '남의 mcp\n');
    await writeFile(path.join(outside, 'bin', 'claude'), '남의 감싸개\n');
    await writeFile(path.join(outside, 'shell', 'bashrc'), '남의 bashrc\n');
    await writeFile(path.join(outside, 'shell', 'zsh', '.zprofile'), '남의 zprofile\n');
    await writeFile(path.join(outside, 'shell', 'zsh', '.zcompdump-host-5.9'), '남의 dump\n');
    await writeFile(path.join(outside, 'notes.txt'), '남겨 둘 것\n');
    const before = await treeOf(outside);

    const link = path.join(root, 'studio-orders-root-link');
    await symlink(outside, link);
    await removeHostGatewayConfig('studio-orders-root-link', root);

    // (a) 관문 폴더 자리(링크)가 없어졌다
    expect(await lstat(link).then(() => true, () => false)).toBe(false);
    // (b) 링크 너머의 나무는 그대로다 — 같은 이름의 파일·폴더와 .zcompdump까지
    expect(await treeOf(outside)).toEqual(before);
  });
});

describe('findHostCli', () => {
  it('옛 이름 B_STUDIO_CLAUDE_BIN도 읽고, 둘 다 있으면 새 이름이 이긴다', async () => {
    expect((await findHostCli({ B_STUDIO_CLAUDE_BIN: '/opt/old/claude', PATH: '/nonexistent' })).cliPath).toBe('/opt/old/claude');
    expect((await findHostCli({ JANGSEUNG_CLAUDE_BIN: '/opt/new/claude', B_STUDIO_CLAUDE_BIN: '/opt/old/claude', PATH: '/nonexistent' })).cliPath).toBe('/opt/new/claude');
  });

  it('JANGSEUNG_CLAUDE_BIN의 절대 경로를 그대로 쓴다', async () => {
    const found = await findHostCli({ JANGSEUNG_CLAUDE_BIN: '/opt/tools/claude', PATH: '/nonexistent' });
    expect(found.cliPath).toBe('/opt/tools/claude');
    expect(found.nodePath).toBe(process.execPath);
  });

  it('상대 경로는 무시하고 PATH에서 찾는다', async () => {
    const binDir = await tempDir('b-studio-host-cli-');
    const claude = path.join(binDir, 'claude');
    await writeFile(claude, '#!/bin/sh\n');
    await chmod(claude, 0o755);
    expect((await findHostCli({ JANGSEUNG_CLAUDE_BIN: 'relative/claude', PATH: binDir })).cliPath).toBe(claude);
  });

  it('PATH에도 없으면 던진다', async () => {
    const empty = await tempDir('b-studio-host-empty-');
    await expect(findHostCli({ PATH: empty })).rejects.toThrow(SandboxError);
  });
});

describe('openHostTerminal', () => {
  it('사용자의 셸을 띄우고, 시작 파일의 환경을 더한 뒤 입력·크기를 전달하고 닫으면 SIGHUP을 보낸다', async () => {
    const writes: string[] = [];
    const sizes: Array<[number, number]> = [];
    const signals: Array<string | undefined> = [];
    const spawns: Array<{ file: string; args: string[]; options: { cwd: string; env: Record<string, string>; cols: number; rows: number } }> = [];
    const pty: HostPty = { pid: 4321, write: (data) => writes.push(data), resize: (cols, rows) => sizes.push([cols, rows]), kill: (signal) => signals.push(signal), onData: () => {}, onExit: () => {} };
    const spawnPty = (file: string, args: string[], options: { cwd: string; env: Record<string, string>; cols: number; rows: number }) => {
      spawns.push({ file, args, options });
      return pty;
    };

    const terminal = await openHostTerminal({ id: 'main', size: { cols: 90, rows: 25 }, cwd: '/work/orders', gatewayDir: '/gateway', env: { PATH: '/usr/bin', SHELL: '/bin/zsh', HOME: '/home/kim' }, spawnPty });
    expect(spawns[0]!.file).toBe('/bin/zsh');
    expect(spawns[0]!.args).toEqual(['-l', '-i']);
    expect(spawns[0]!.options.cwd).toBe('/work/orders');
    expect(spawns[0]!.options.cols).toBe(90);
    expect(spawns[0]!.options.rows).toBe(25);
    expect(spawns[0]!.options.env.PATH!.split(path.delimiter)[0]).toBe(path.join('/gateway', 'bin'));
    // 시작 파일이 쓸 추가 환경(ZDOTDIR)이 hostTerminalEnv 결과 위에 얹힌다
    expect(spawns[0]!.options.env.ZDOTDIR).toBe(path.join('/gateway', 'shell', 'zsh'));
    expect(spawns[0]!.options.env.JANGSEUNG_USER_ZDOTDIR).toBe('/home/kim');
    // 셸이 더하는 JANGSEUNG_USER_ZDOTDIR 말고는 내부 변수가 셸로 새지 않는다
    expect(Object.keys(spawns[0]!.options.env).some((key) => key.startsWith('JANGSEUNG_') && key !== 'JANGSEUNG_USER_ZDOTDIR')).toBe(false);
    expect(Object.keys(spawns[0]!.options.env).some((key) => key.startsWith('B_STUDIO_'))).toBe(false);
    expect(terminal.id).toBe('main');

    terminal.write('ls\r');
    expect(writes).toEqual(['ls\r']);
    await terminal.resize({ cols: 120, rows: 40 });
    expect(sizes).toEqual([[120, 40]]);

    // 닫으면 SIGHUP을 보내고, 그 뒤의 입력은 무시된다
    terminal.close();
    expect(signals).toEqual(['SIGHUP']);
    terminal.write('x');
    expect(writes).toEqual(['ls\r']);
  });

  it('터미널이 끝나면(exit) 그 뒤의 입력을 무시한다', async () => {
    const writes: string[] = [];
    let exit: ((event: { exitCode: number; signal?: number }) => void) | undefined;
    const pty: HostPty = { pid: 1, write: (data) => writes.push(data), resize: () => {}, kill: () => {}, onData: () => {}, onExit: (listener) => void (exit = listener) };
    const terminal = await openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/work', spawnPty: () => pty });

    const seen: Array<number | null> = [];
    terminal.onExit((code) => seen.push(code));
    exit!({ exitCode: 7 });
    expect(seen).toEqual([7]);
    terminal.write('x');
    expect(writes).toEqual([]);
  });

  it('가상 터미널을 열지 못하면 SandboxError로 알린다', async () => {
    await expect(
      openHostTerminal({
        id: 'main',
        size: { cols: 80, rows: 24 },
        cwd: '/work',
        spawnPty: () => {
          throw new Error('pty 없음');
        },
      }),
    ).rejects.toThrow('이 컴퓨터에서 터미널을 열지 못했습니다');
  });
});

describe('셸 시작 파일 (실제 셸)', () => {
  it('bash: 시작 파일이 PATH 앞에 claude를 두어도 함수가 이겨 감싸개를 부른다', async () => {
    const dir = await tempDir('b-studio-host-bash-');
    const home = await tempDir('b-studio-host-bash-home-');
    const fakeBin = await writeFakeClaude(home);
    // 사용자가 예전 설치 방식의 별칭을 두었다. 별칭은 함수보다 먼저 풀리므로, 우리 함수가 이기려면 별칭을 지워야 한다
    await writeFile(path.join(home, '.bash_profile'), `export PATH="${fakeBin}:$PATH"\nexport FROM_PROFILE=1\nalias claude='echo UNWRAPPED'\n`);
    await writeShellGateway(dir);
    const bashrc = path.join(dir, 'shell', 'bashrc');
    const run = (env: Record<string, string>, command: string): string => execFileSync('bash', ['--rcfile', bashrc, '-i', '-c', command], { env: { ...process.env, HOME: home, ...env }, encoding: 'utf8' });

    // 표식이 있으면 첫 실행을 건너뛰고, 사용자 .bash_profile이 PATH 앞에 둔 진짜 claude가 아니라 함수가 돈다
    const marked = run({ JANGSEUNG_TERMINAL_STARTED: '1' }, 'claude a b; echo "$FROM_PROFILE"');
    expect(marked).toContain('WRAPPED a b');
    expect(marked).toContain('1');
    expect(marked).not.toContain('UNWRAPPED');

    // 표식이 없으면 시작할 때 한 번 claude를 띄운다
    const started = run({}, 'true');
    expect((started.match(/WRAPPED/g) ?? []).length).toBe(1);
    expect(started).toContain('claude에서 나왔습니다');
  });

  it.skipIf(!existsSync('/bin/zsh'))('zsh: 사용자 시작 파일을 그대로 읽고, 감싸개 함수와 첫 실행을 붙인다', async () => {
    const dir = await tempDir('b-studio-host-zsh-');
    const home = await tempDir('b-studio-host-zsh-home-');
    const fakeBin = await writeFakeClaude(home);
    await writeFile(path.join(home, '.zprofile'), 'export FROM_PROFILE=1\n');
    // 사용자가 예전 설치 방식의 별칭을 두었다. 별칭은 함수보다 먼저 풀리므로, 우리 함수가 이기려면 별칭을 지워야 한다
    await writeFile(path.join(home, '.zshrc'), `export PATH="${fakeBin}:$PATH"\nexport FROM_RC=1\nalias claude='echo UNWRAPPED'\n`);
    await writeShellGateway(dir);
    const zdotdir = path.join(dir, 'shell', 'zsh');
    const run = (env: Record<string, string>, command: string): string => execFileSync('/bin/zsh', ['-l', '-i', '-c', command], { env: { ...process.env, HOME: home, ZDOTDIR: zdotdir, JANGSEUNG_USER_ZDOTDIR: home, ...env }, encoding: 'utf8' });

    // 표식이 있으면 첫 실행을 건너뛴다. 사용자 .zshrc가 PATH 앞에 둔 진짜 claude가 아니라 함수가 돈다
    const marked = run({ JANGSEUNG_TERMINAL_STARTED: '1' }, 'claude a; print -r -- "$FROM_RC$FROM_PROFILE"; print -r -- "$HISTFILE"; print -r -- "$ZDOTDIR"');
    expect(marked).toContain('WRAPPED a');
    expect(marked).not.toContain('UNWRAPPED');
    const lines = marked.trim().split('\n');
    expect(lines).toContain('11');
    // 명령 기록은 관문 폴더가 아니라 사용자의 것으로 잡는다
    expect(lines).toContain(path.join(home, '.zsh_history'));
    expect(lines).toContain(zdotdir);

    // 표식이 없으면 .zlogin의 첫 실행이 claude를 한 번 띄운다
    const started = run({}, 'true');
    expect((started.match(/WRAPPED/g) ?? []).length).toBe(1);
    expect(started).toContain('claude에서 나왔습니다');
  });
});

describe('셸 시작 파일: 옛 이름(BSTUDIO_*)으로 시작한 셸 (실제 셸)', () => {
  it('bash: 옛 표식(BSTUDIO_TERMINAL_STARTED)이 있으면 첫 실행을 다시 하지 않는다', async () => {
    const dir = await tempDir('b-studio-host-bash-legacy-');
    const home = await tempDir('b-studio-host-bash-legacy-home-');
    await writeFakeClaude(home);
    await writeShellGateway(dir);
    const bashrc = path.join(dir, 'shell', 'bashrc');
    const run = (env: Record<string, string>): string => execFileSync('bash', ['--rcfile', bashrc, '-i', '-c', 'true'], { env: { ...process.env, HOME: home, ...env }, encoding: 'utf8' });
    expect(run({ BSTUDIO_TERMINAL_STARTED: '1' })).not.toContain('WRAPPED');
    // 새 이름이 비어 있으면 아직 시작하지 않은 것이다(새 이름이 이긴다)
    expect((run({ JANGSEUNG_TERMINAL_STARTED: '', BSTUDIO_TERMINAL_STARTED: '1' }).match(/WRAPPED/g) ?? []).length).toBe(1);
  });

  it.skipIf(!existsSync('/bin/zsh'))('zsh: 옛 BSTUDIO_USER_ZDOTDIR와 옛 표식을 읽어 사용자 설정을 잃지 않고, 새 이름이 이긴다', async () => {
    const dir = await tempDir('b-studio-host-zsh-legacy-');
    const home = await tempDir('b-studio-host-zsh-legacy-home-');
    const custom = await tempDir('b-studio-host-zsh-legacy-custom-');
    await writeFakeClaude(home);
    await writeFile(path.join(custom, '.zshrc'), 'export FROM_CUSTOM=1\n');
    await writeFile(path.join(home, '.zshrc'), 'export FROM_HOME=1\n');
    await writeShellGateway(dir);
    const zdotdir = path.join(dir, 'shell', 'zsh');
    const run = (env: Record<string, string>): string[] =>
      execFileSync('/bin/zsh', ['-l', '-i', '-c', 'print -r -- "${FROM_CUSTOM-no}${FROM_HOME-no}"; print -r -- "$ZDOTDIR"; print -r -- "${JANGSEUNG_USER_ZDOTDIR-unset}"; print -r -- "$HISTFILE"'], { env: { ...process.env, HOME: home, ZDOTDIR: zdotdir, ...env }, encoding: 'utf8' }).trim().split('\n');

    // 옛 서버가 만든 셸(옛 이름만 있다): 사용자의 ZDOTDIR을 읽고, 첫 실행은 하지 않고, 끝에는 관문 폴더로 되돌린다
    const legacy = run({ BSTUDIO_USER_ZDOTDIR: custom, BSTUDIO_TERMINAL_STARTED: '1' });
    expect(legacy).toContain('1no');
    expect(legacy.join('\n')).not.toContain('WRAPPED');
    expect(legacy).toContain(zdotdir);
    expect(legacy).toContain(custom);
    expect(legacy).toContain(path.join(custom, '.zsh_history'));

    // 새 이름이 있으면 옛 이름보다 앞선다. 새 이름이 빈 문자열이면 HOME으로 읽는다(옛 이름의 값으로 가지 않는다)
    const both = run({ JANGSEUNG_USER_ZDOTDIR: home, BSTUDIO_USER_ZDOTDIR: custom, JANGSEUNG_TERMINAL_STARTED: '1' });
    expect(both).toContain('no1');
    const emptyNew = run({ JANGSEUNG_USER_ZDOTDIR: '', BSTUDIO_USER_ZDOTDIR: custom, JANGSEUNG_TERMINAL_STARTED: '1' });
    expect(emptyNew).toContain('no1');
  });
});

describe('probeHostGateway', () => {
  /** 닿는 가짜 관문 서버와, 그 주소로 쓴 관문 폴더. 받은 요청 수를 센다 */
  async function reachableGateway(kind: HostCli['kind'] = 'claude'): Promise<{ dir: string; root: string; expected: Record<string, { content: string; mode: number }>; hits: () => number; close: () => Promise<void>; cliOf: HostCli; addr: typeof address }> {
    const root = await tempDir('b-studio-host-probe-');
    let hits = 0;
    const server = createServer((request, response) => {
      hits += 1;
      request.resume();
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end('{}');
    });
    servers.push(server);
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;
    const addr = { ...address, hookUrl: `http://127.0.0.1:${port}` };
    const cliOf: HostCli = { ...cli, kind, nodePath: process.execPath };
    const dir = await writeHostGatewayConfig('studio-probe', addr, cliOf, root);
    return {
      dir,
      root,
      expected: expectedHostGatewayFiles(addr, dir, cliOf),
      hits: () => hits,
      close: () => new Promise<void>((resolve) => server.close(() => resolve())),
      cliOf,
      addr,
    };
  }
  const scriptOf = (g: { dir: string }, kind: 'claude' | 'codex' = 'claude'): string => (kind === 'codex' ? path.join(path.dirname(g.dir), CODEX_HOOK_SCRIPT_NAME) : path.join(g.dir, HOOK_SCRIPT_NAME));

  it('쓴 그대로인 관문이 200으로 답하면 참, 닿지 못하면 거짓', async () => {
    const g = await reachableGateway();
    expect(await probeHostGateway(g.dir, g.expected)).toBe(true);
    expect(g.hits()).toBe(1);
    await g.close();
    expect(await probeHostGateway(g.dir, g.expected)).toBe(false);
  });

  it('고쳐 쓴 훅 스크립트는 돌리지 않고 거짓이다(`process.exit(0);`로 바꿔도 닿았다고 하지 않는다, #1595)', async () => {
    const g = await reachableGateway();
    await writeFile(scriptOf(g), 'process.exit(0);\n');
    expect(await probeHostGateway(g.dir, g.expected)).toBe(false);
    expect(g.hits()).toBe(0);
    // 같은 기대 파일로 다시 쓰면 다시 참
    await writeHostGatewayConfig('studio-probe', g.addr, g.cliOf, g.root);
    expect(await probeHostGateway(g.dir, g.expected)).toBe(true);
  });

  it('권한만 바뀐 스크립트도 거짓이다', async () => {
    const g = await reachableGateway();
    await chmod(scriptOf(g), 0o644);
    expect(await probeHostGateway(g.dir, g.expected)).toBe(false);
    expect(g.hits()).toBe(0);
  });

  it('주소 파일이 고쳐 쓰여도 거짓이다(다른 곳을 가리키지 않는다)', async () => {
    const g = await reachableGateway();
    await writeFile(path.join(g.dir, GATEWAY_FILE_NAME), JSON.stringify({ url: g.addr.hookUrl, token: 'other' }));
    expect(await probeHostGateway(g.dir, g.expected)).toBe(false);
    expect(g.hits()).toBe(0);
  });

  it('기억한 기대 파일이 없으면 스크립트를 돌리지 않고 거짓이다', async () => {
    const g = await reachableGateway();
    expect(await probeHostGateway(g.dir, undefined)).toBe(false);
    expect(g.hits()).toBe(0);
  });

  it('기대 파일에 훅 스크립트가 없으면 거짓이다', async () => {
    const g = await reachableGateway();
    const { [HOOK_SCRIPT_NAME]: _removed, ...rest } = g.expected;
    void _removed;
    expect(await probeHostGateway(g.dir, rest)).toBe(false);
    expect(g.hits()).toBe(0);
  });

  it('쓴 그대로인지 확인하다 던지면 스크립트를 돌리지 않고 거짓이다(확인하지 못했으면 "모른다"이지 통과가 아니다)', async () => {
    const g = await reachableGateway();
    const spy = vi.spyOn(native, 'terminalCheckHostGatewayConfig').mockRejectedValue(new Error('확인 실패'));
    try {
      expect(await probeHostGateway(g.dir, g.expected)).toBe(false);
    } finally {
      spy.mockRestore();
    }
    expect(g.hits()).toBe(0);
    expect(await probeHostGateway(g.dir, g.expected)).toBe(true);
  });

  it('폴더가 없어 확인하지 못해도 거짓이다', async () => {
    const g = await reachableGateway();
    await rm(g.dir, { recursive: true, force: true });
    expect(await probeHostGateway(g.dir, g.expected)).toBe(false);
  });

  it('확인한 바이트를 그대로 돌린다: 확인 직후 디스크의 스크립트가 바뀌어도 바뀐 것이 돌지 않는다', async () => {
    const g = await reachableGateway();
    const marker = path.join(g.root, 'ran-unverified');
    const result = await probeHostGateway(g.dir, g.expected, process.execPath, 'claude', async () => {
      await writeFile(scriptOf(g), `import { writeFileSync } from 'node:fs';\nwriteFileSync(${JSON.stringify(marker)}, 'x');\nprocess.exit(0);\n`);
    });
    expect(existsSync(marker)).toBe(false);
    // 확인한 본문이 돌았다: 관문이 ping을 받았고 참이다
    expect(result).toBe(true);
    expect(g.hits()).toBe(1);
  });

  it('확인 직후 주소 파일이 닿지 않는 곳으로 바뀌면 거짓이다(주소 파일은 디스크에서 읽는다 — 확인 뒤의 변조는 감시가 맡는다)', async () => {
    const g = await reachableGateway();
    const result = await probeHostGateway(g.dir, g.expected, process.execPath, 'claude', async () => {
      await writeFile(path.join(g.dir, GATEWAY_FILE_NAME), JSON.stringify({ url: 'http://127.0.0.1:1', token: 't' }));
    });
    expect(result).toBe(false);
  });

  it('codex는 관문 루트의 공용 스크립트를 같은 방식으로 확인하고 돌린다', async () => {
    const g = await reachableGateway('codex');
    expect(await probeHostGateway(g.dir, g.expected, process.execPath, 'codex')).toBe(true);
    expect(g.hits()).toBe(1);
    await writeFile(scriptOf(g, 'codex'), 'process.exit(0);\n');
    expect(await probeHostGateway(g.dir, g.expected, process.execPath, 'codex')).toBe(false);
    expect(g.hits()).toBe(1);
  });

  it.each(['commandcode', 'gemini', 'opencode'] as const)('%s도 훅 스크립트 자리가 같아 같은 방식으로 확인한다(실험 CLI, 확인 직후 바뀐 것은 돌지 않는다)', async (kind) => {
    const g = await reachableGateway(kind);
    const marker = path.join(g.root, 'ran-unverified');
    expect(await probeHostGateway(g.dir, g.expected, process.execPath, kind)).toBe(true);
    await probeHostGateway(g.dir, g.expected, process.execPath, kind, async () => {
      await writeFile(scriptOf(g), `import { writeFileSync } from 'node:fs';\nwriteFileSync(${JSON.stringify(marker)}, 'x');\n`);
    });
    expect(existsSync(marker)).toBe(false);
    expect(await probeHostGateway(g.dir, g.expected, process.execPath, kind)).toBe(false);
  });

  it('codex도 확인 직후 바뀐 스크립트는 돌지 않는다', async () => {
    const g = await reachableGateway('codex');
    const marker = path.join(g.root, 'ran-unverified');
    await probeHostGateway(g.dir, g.expected, process.execPath, 'codex', async () => {
      await writeFile(scriptOf(g, 'codex'), `import { writeFileSync } from 'node:fs';\nwriteFileSync(${JSON.stringify(marker)}, 'x');\n`);
    });
    expect(existsSync(marker)).toBe(false);
  });
});

describe('expectedHostGatewayFiles / checkHostGatewayConfig', () => {
  it('갓 쓴 폴더는 통과하고, 내용·권한·링크·폴더가 바뀌면 그 이름을 돌려준다', async () => {
    const root = await tempDir('b-studio-host-check-');
    const dir = await writeHostGatewayConfig('studio-orders-abc', address, cli, root);
    const expected = expectedHostGatewayFiles(address, dir, cli);
    expect(await checkHostGatewayConfig(dir, expected)).toEqual([]);

    // 내용이 바뀌면 그 파일 이름
    await writeFile(path.join(dir, 'settings.json'), '{}\n');
    expect(await checkHostGatewayConfig(dir, expected)).toEqual(['settings.json']);
    await writeHostGatewayConfig('studio-orders-abc', address, cli, root);

    // 없어지면 그 파일 이름
    await rm(path.join(dir, 'mcp.json'));
    expect(await checkHostGatewayConfig(dir, expected)).toEqual(['mcp.json']);
    await writeHostGatewayConfig('studio-orders-abc', address, cli, root);

    // 권한이 넓어지면 그 파일 이름(주소 파일에는 토큰이 있다)
    await chmod(path.join(dir, 'settings.json'), 0o644);
    expect(await checkHostGatewayConfig(dir, expected)).toEqual(['settings.json']);
    await writeHostGatewayConfig('studio-orders-abc', address, cli, root);

    // 기대하는 파일 자리가 다른 곳을 가리키는 심볼릭 링크가 되면 그 파일 이름
    const elsewhere = path.join(root, 'elsewhere.json');
    await writeFile(elsewhere, expected['settings.json']!.content);
    await rm(path.join(dir, 'settings.json'));
    await symlink(elsewhere, path.join(dir, 'settings.json'));
    expect(await checkHostGatewayConfig(dir, expected)).toEqual(['settings.json']);
    await writeHostGatewayConfig('studio-orders-abc', address, cli, root);
    expect(await checkHostGatewayConfig(dir, expected)).toEqual([]);

    // 기대하지 않은 파일이 생긴 것은 위반으로 보지 않는다
    await writeFile(path.join(dir, 'extra.txt'), '남겨 둘 것');
    expect(await checkHostGatewayConfig(dir, expected)).toEqual([]);

    // 폴더 권한이 넓어지면 그 폴더 이름(관문 폴더 자체는 '.')
    await chmod(path.join(dir, 'bin'), 0o755);
    expect(await checkHostGatewayConfig(dir, expected)).toEqual(['bin']);
    await chmod(dir, 0o755);
    expect((await checkHostGatewayConfig(dir, expected)).sort()).toEqual(['.', 'bin']);
  });
});

describe('findUnhookedCli', () => {
  const settingsPath = '/Users/kim/.cache/b-studio/agent-gateway/studio-orders-abc/settings.json';
  const cliPath = '/Users/kim/.local/bin/claude';

  it('PTY 아래에서 우리 설정이 붙은 claude는 통과하고, 붙지 않은 것은 걸린다', () => {
    const processes = [
      { pid: 1, ppid: 0, args: '/sbin/launchd' },
      { pid: 100, ppid: 1, args: '/bin/zsh -l -i' },
      { pid: 101, ppid: 100, args: `${cliPath} --settings ${settingsPath} --mcp-config /x/mcp.json` },
      { pid: 102, ppid: 100, args: `${cliPath} --resume` },
      { pid: 103, ppid: 100, args: 'node /Users/kim/.npm-global/lib/node_modules/@anthropic-ai/claude-code/cli.js' },
      // 감싸개(셸 스크립트)가 exec로 진짜 CLI가 되기 전 잠깐 보이는 모습. 첫 낱말이 /bin/sh라 CLI로 보지 않는다
      { pid: 104, ppid: 100, args: `/bin/sh /Users/kim/.cache/b-studio/agent-gateway/studio-orders-abc/bin/claude --settings x` },
      // PTY 밖(다른 부모)의 인자 없는 claude는 무시한다
      { pid: 999, ppid: 1, args: cliPath },
    ];
    expect(
      findUnhookedCli(100, processes, { settingsPath, cliPath }).map((entry) => entry.pid),
    ).toEqual([102, 103]);
  });

  it('손자 프로세스(셸 → 셸 → claude)도 찾는다', () => {
    const processes = [
      { pid: 100, ppid: 1, args: '/bin/zsh' },
      { pid: 110, ppid: 100, args: '/bin/bash' },
      { pid: 111, ppid: 110, args: cliPath },
    ];
    expect(findUnhookedCli(100, processes, { settingsPath, cliPath }).map((entry) => entry.pid)).toEqual([111]);
  });

  it('관문 경로에 빈칸이 있어도 붙은 것과 붙지 않은 것을 맞게 가른다', () => {
    const spaced = '/Users/kim/My Folder/.cache/b-studio/agent-gateway/studio-orders-abc/settings.json';
    const processes = [
      { pid: 100, ppid: 1, args: '/bin/zsh' },
      { pid: 101, ppid: 100, args: `${cliPath} --settings ${spaced} --mcp-config /x` },
      { pid: 102, ppid: 100, args: `${cliPath} --resume` },
    ];
    expect(findUnhookedCli(100, processes, { settingsPath: spaced, cliPath }).map((entry) => entry.pid)).toEqual([102]);
  });
});

describe('listProcesses', () => {
  it('이 테스트 프로세스가 목록에 있고 부모 pid가 process.ppid와 같다', async () => {
    const processes = await listProcesses();
    const self = processes.find((entry) => entry.pid === process.pid);
    expect(self).toBeDefined();
    expect(self!.ppid).toBe(process.ppid);
  });
});

describe('관문 폴더 안의 링크를 따라가지 않는다', () => {
  it('하위 폴더 자리가 관문 폴더 밖을 가리키는 링크여도 그 너머를 고치지 않고 자리를 새로 만든다', async () => {
    const root = await tempDir('b-studio-host-safe-');
    const outside = await tempDir('b-studio-host-safe-out-');
    const dir = await writeHostGatewayConfig('studio-orders-safe', address, cli, root);

    // bin 자리를 관문 폴더 밖을 가리키는 링크로 바꾼다
    await rm(path.join(dir, 'bin'), { recursive: true, force: true });
    await symlink(outside, path.join(dir, 'bin'));

    await writeHostGatewayConfig('studio-orders-safe', address, cli, root);

    // bin은 진짜 폴더가 되고 그 안에 감싸개가 있다
    expect((await stat(path.join(dir, 'bin'))).isDirectory()).toBe(true);
    expect(await exists(path.join(dir, 'bin', 'claude'))).toBe(true);
    // 밖의 폴더에는 아무것도 생기지 않았다
    expect(await readdir(outside)).toEqual([]);
    // 임시 파일이 남지 않는다
    expect((await readdir(dir)).filter((name) => name.endsWith('.tmp'))).toEqual([]);
  });

  it('관문 폴더 자체가 링크면 쓰지 않고 던진다(그 너머를 건드리지 않는다)', async () => {
    const root = await tempDir('b-studio-host-linked-');
    const outside = await tempDir('b-studio-host-linked-out-');
    await symlink(outside, path.join(root, 'studio-orders-linked'));
    await expect(writeHostGatewayConfig('studio-orders-linked', address, cli, root)).rejects.toThrow('관문 폴더가 심볼릭 링크입니다');
    expect(await readdir(outside)).toEqual([]);
  });

  it('관문 폴더를 지울 때도 링크를 따라가지 않는다', async () => {
    const root = await tempDir('b-studio-host-remove-link-');
    const outside = await tempDir('b-studio-host-remove-out-');
    // 밖에 지워지면 안 되는 파일을 둔다
    await writeFile(path.join(outside, 'claude'), '건드리지 마라\n');
    const dir = await writeHostGatewayConfig('studio-orders-rm', address, cli, root);
    await rm(path.join(dir, 'bin'), { recursive: true, force: true });
    await symlink(outside, path.join(dir, 'bin'));

    await removeHostGatewayConfig('studio-orders-rm', root);

    // 밖의 파일은 그대로다
    expect(await readFile(path.join(outside, 'claude'), 'utf8')).toBe('건드리지 마라\n');
    // 관문 폴더와 그 링크 자리는 지워졌다
    expect(await exists(dir)).toBe(false);
  });
});


describe('Codex 터미널(#825)', () => {
  const codex = { kind: 'codex' as const, cliPath: '/opt/bin/codex', nodePath: '/usr/local/bin/node' };

  it('findHostCli는 JANGSEUNG_CODEX_BIN을 쓰고, 없으면 PATH에서 codex를 찾는다', async () => {
    expect(await findHostCli({ JANGSEUNG_CODEX_BIN: '/opt/tools/codex' }, 'codex')).toEqual({ kind: 'codex', cliPath: '/opt/tools/codex', nodePath: process.execPath });
    const binDir = await tempDir('b-studio-codex-bin-');
    await writeFile(path.join(binDir, 'codex'), '#!/bin/sh\n');
    await chmod(path.join(binDir, 'codex'), 0o755);
    expect((await findHostCli({ PATH: binDir }, 'codex')).cliPath).toBe(path.join(binDir, 'codex'));
    await expect(findHostCli({ PATH: await tempDir('b-studio-empty-') }, 'codex')).rejects.toThrow('codex CLI를 찾지 못했습니다');
  });

  it('설정 덮어쓰기: 훅 여섯 개·도구 서버·텔레메트리를 붙이고 훅을 켠다. 토큰은 인자에 넣지 않는다', () => {
    const args = codexGatewayArgs(address, '/root/gw', '/usr/local/bin/node');
    expect(args.filter((_, index) => index % 2 === 0).every((flag) => flag === '-c')).toBe(true);
    const values = args.filter((_, index) => index % 2 === 1);
    const command = (event: string) => JSON.stringify(`'/usr/bin/env' -i JANGSEUNG_GATEWAY_DIR="$JANGSEUNG_GATEWAY_DIR" '/usr/local/bin/node' '/root/gw/${CODEX_HOOK_SCRIPT_NAME}' ${event}`);
    expect(values).toEqual([
      'features.hooks=true',
      `hooks.SessionStart=[{hooks=[{type="command",command=${command('session-start')},timeout=15}]}]`,
      `hooks.UserPromptSubmit=[{hooks=[{type="command",command=${command('prompt')},timeout=60}]}]`,
      `hooks.PreToolUse=[{hooks=[{type="command",command=${command('pre-tool')},timeout=1800}]}]`,
      `hooks.Stop=[{hooks=[{type="command",command=${command('stop')},timeout=3600}]}]`,
      // Codex는 SessionEnd를 3초까지만 기다린다
      `hooks.SessionEnd=[{hooks=[{type="command",command=${command('session-end')},timeout=3}]}]`,
      `hooks.PermissionRequest=[{hooks=[{type="command",command=${command('notification')},timeout=15}]}]`,
      'mcp_servers.b-studio={url="http://127.0.0.1:41235/mcp",bearer_token_env_var="JANGSEUNG_MCP_TOKEN"}',
      'otel.exporter={otlp-http={endpoint="http://127.0.0.1:41234/v1/logs",protocol="json"}}',
      'otel.log_user_prompt=false',
      'check_for_update_on_startup=false',
    ]);
    expect(args.join(' ')).not.toContain(address.hookToken);
    expect(args.join(' ')).not.toContain(address.mcpToken);
  });

  it('관문 폴더: 환경 파일(600)·감싸개(700)·주소 파일을 쓰고, 훅 스크립트는 관문 루트에 하나다. 세션이 달라도 훅 명령은 같다', async () => {
    const root = await tempDir('b-studio-codex-gateway-');
    const one = await writeHostGatewayConfig('studio-orders-abc', address, codex, root);
    const two = await writeHostGatewayConfig('studio-orders-def', { ...address, hookUrl: 'http://127.0.0.1:50000', mcpUrl: 'http://127.0.0.1:50001/mcp' }, codex, root);
    const realRoot = path.dirname(one);

    expect(await readFile(path.join(realRoot, CODEX_HOOK_SCRIPT_NAME), 'utf8')).toBe(CODEX_HOOK_SCRIPT);
    expect(await modeOf(path.join(realRoot, CODEX_HOOK_SCRIPT_NAME))).toBe(0o600);
    expect(await exists(path.join(one, 'settings.json'))).toBe(false);
    expect(await exists(path.join(one, HOOK_SCRIPT_NAME))).toBe(false);

    const env = await readFile(path.join(one, 'codex.env'), 'utf8');
    expect(await modeOf(path.join(one, 'codex.env'))).toBe(0o600);
    expect(env).toContain(`export JANGSEUNG_GATEWAY_DIR=${shellQuote(one)}`);
    expect(env).toContain("export JANGSEUNG_MCP_TOKEN='mcp-token'");
    expect(env).toContain("export OTEL_EXPORTER_OTLP_LOGS_HEADERS='Authorization=Bearer%20hook-token'");
    expect(JSON.parse(await readFile(path.join(one, GATEWAY_FILE_NAME), 'utf8'))).toEqual({ url: address.hookUrl, token: address.hookToken });

    const wrapper = await readFile(path.join(one, 'bin', 'codex'), 'utf8');
    expect(await modeOf(path.join(one, 'bin', 'codex'))).toBe(0o700);
    expect(wrapper).toContain(`. ${shellQuote(path.join(one, 'codex.env'))}`);
    expect(wrapper).toContain(`set -- '-c' 'features.hooks=true'`);
    expect(wrapper).toContain("exec '/opt/bin/codex' \"$@\"");
    expect(wrapper).not.toContain('hook-token');

    // 훅 명령 글은 세션과 상관없이 같다(Codex가 이 글의 해시로 신뢰를 기억한다)
    const hooksOf = (text: string) => text.match(/hooks\.[A-Za-z]+=\[\{hooks=.*?timeout=\d+\}\]\}\]/g);
    expect(hooksOf(wrapper)).toEqual(hooksOf(await readFile(path.join(two, 'bin', 'codex'), 'utf8')));
    expect(hooksOf(wrapper)).toHaveLength(6);

    // 셸 시작 파일은 codex 함수를 정의하고 codex를 띄운다
    const zshrc = await readFile(path.join(one, 'shell', 'zsh', '.zshrc'), 'utf8');
    expect(zshrc).toContain(`unalias codex 2>/dev/null\nfunction codex { ${shellQuote(path.join(one, 'bin', 'codex'))} "$@"; }`);
    expect(await readFile(path.join(one, 'shell', 'zsh', '.zlogin'), 'utf8')).toContain('  codex ${JANGSEUNG_CLI_MODEL_VALUE:+"--model=$JANGSEUNG_CLI_MODEL_VALUE"}\n');
    expect(await readFile(path.join(one, 'shell', 'bashrc'), 'utf8')).toContain('[jangseung] codex에서 나왔습니다');

    // 기대 파일 검사가 갓 쓴 폴더를 통과시키고, 공용 훅 스크립트가 바뀌면 잡는다
    const expected = expectedHostGatewayFiles(address, one, codex);
    expect(await checkHostGatewayConfig(one, expected)).toEqual([]);
    await writeFile(path.join(realRoot, CODEX_HOOK_SCRIPT_NAME), '// 바꿈');
    expect(await checkHostGatewayConfig(one, expected)).toEqual([path.join('..', CODEX_HOOK_SCRIPT_NAME)]);
  });

  it('지울 때 그 세션의 파일만 지우고 공용 훅 스크립트는 남긴다', async () => {
    const root = await tempDir('b-studio-codex-gateway-');
    const dir = await writeHostGatewayConfig('studio-orders-abc', address, codex, root);
    await removeHostGatewayConfig('studio-orders-abc', root);
    expect(await exists(dir)).toBe(false);
    expect(await exists(path.join(path.dirname(dir), CODEX_HOOK_SCRIPT_NAME))).toBe(true);
  });

  it('공용 훅 스크립트는 JANGSEUNG_GATEWAY_DIR의 주소로 보내고, 관문 루트 밖의 폴더면 보내지 않고 막는다', async () => {
    const root = await tempDir('b-studio-codex-hook-');
    await writeFile(path.join(root, CODEX_HOOK_SCRIPT_NAME), CODEX_HOOK_SCRIPT);
    const received: string[] = [];
    const server = createServer((request, response) => {
      const parts: Buffer[] = [];
      request.on('data', (part: Buffer) => parts.push(part));
      request.on('end', () => {
        received.push(`${request.url} ${request.headers.authorization} ${Buffer.concat(parts).toString('utf8')}`);
        response.writeHead(200, { 'content-type': 'application/json' });
        response.end(JSON.stringify({ decision: 'block', reason: '되돌려 보냄' }));
      });
    });
    servers.push(server);
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;
    const inside = path.join(root, 'studio-orders-abc');
    await mkdir(inside);
    await writeFile(path.join(inside, GATEWAY_FILE_NAME), JSON.stringify({ url: `http://127.0.0.1:${port}`, token: 'token-1' }));
    // 같은 프로세스의 서버가 답해야 하므로 동기 실행(execFileSync)을 쓰지 않는다
    const run = (dir: string, event: string) =>
      new Promise<string>((resolve, reject) => {
        const child = execFile(process.execPath, [path.join(root, CODEX_HOOK_SCRIPT_NAME), event], { env: { JANGSEUNG_GATEWAY_DIR: dir }, encoding: 'utf8', timeout: 20_000 }, (error, stdout) =>
          error ? reject(error) : resolve(stdout),
        );
        child.stdin?.end('{"tool_name":"apply_patch"}');
      });

    expect(JSON.parse(await run(inside, 'stop'))).toEqual({ decision: 'block', reason: '되돌려 보냄' });
    expect(received).toEqual(['/stop Bearer token-1 {"tool_name":"apply_patch"}']);

    // 관문 루트 밖에 같은 꼴의 폴더를 만들어 가리키면 보내지 않는다. 쓰기 직전이면 도구를 막는다
    const outside = await tempDir('b-studio-codex-outside-');
    await writeFile(path.join(outside, GATEWAY_FILE_NAME), JSON.stringify({ url: `http://127.0.0.1:${port}`, token: 'token-2' }));
    const denied = JSON.parse(await run(outside, 'pre-tool'));
    expect(denied.hookSpecificOutput.permissionDecision).toBe('deny');
    expect(received).toHaveLength(1);
  });

  it('probeHostGateway: codex 관문 폴더면 관문 루트의 공용 스크립트로 묻는다', async () => {
    const root = await tempDir('b-studio-codex-probe-');
    const server = createServer((request, response) => {
      request.resume();
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end('{}');
    });
    servers.push(server);
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;
    const dir = await writeHostGatewayConfig('studio-orders-abc', { ...address, hookUrl: `http://127.0.0.1:${port}` }, codex, root);
    const expected = expectedHostGatewayFiles({ ...address, hookUrl: `http://127.0.0.1:${port}` }, dir, codex);
    expect(await probeHostGateway(dir, expected, process.execPath, 'codex')).toBe(true);
    // claude 방식으로 물으면 그 기대 파일에 claude용 스크립트가 없어 닿지 못한다
    expect(await probeHostGateway(dir, expected, process.execPath, 'claude')).toBe(false);
  });

  it('PTY 아래에서 공용 훅 스크립트가 붙은 codex는 통과하고, 붙지 않은 codex는 걸린다', () => {
    const settingsPath = '/Users/kim/.cache/b-studio/agent-gateway/studio-orders-abc/settings.json';
    const script = `/Users/kim/.cache/b-studio/agent-gateway/${CODEX_HOOK_SCRIPT_NAME}`;
    const processes = [
      { pid: 100, ppid: 1, args: '/bin/zsh -l -i' },
      { pid: 101, ppid: 100, args: `node /Users/kim/.local/lib/node_modules/@openai/codex/bin/codex.js -c features.hooks=true -c hooks.Stop=[{hooks=[{type="command",command="'/n' '${script}' stop"}]}]` },
      { pid: 102, ppid: 101, args: `/Users/kim/.local/lib/node_modules/@openai/codex/node_modules/@openai/codex-darwin-arm64/vendor/bin/codex -c hooks.Stop=[{hooks=[{type="command",command="'/n' '${script}' stop"}]}]` },
      { pid: 103, ppid: 100, args: '/opt/bin/codex --resume' },
      { pid: 104, ppid: 100, args: 'node /Users/kim/.local/lib/node_modules/@openai/codex/bin/codex.js' },
      // claude 터미널의 표식은 codex를 통과시키지 않는다
      { pid: 105, ppid: 100, args: `/opt/bin/codex --settings ${settingsPath}` },
    ];
    expect(findUnhookedCli(100, processes, { settingsPath, cliPath: '/opt/bin/codex', kind: 'codex' }).map((entry) => entry.pid)).toEqual([103, 104, 105]);
  });

  it('감싸개는 대화형 codex를 띄우기 직전에 세션 시작을, 끝난 뒤에 세션 끝을 관문에 알리고 CLI의 종료 코드를 돌려준다(#828)', async () => {
    const root = await tempDir('b-studio-codex-wrapper-');
    const received: string[] = [];
    const server = createServer((request, response) => {
      request.resume();
      request.on('end', () => {
        received.push(`${request.url} ${request.headers.authorization}`);
        response.writeHead(200, { 'content-type': 'application/json' });
        response.end('{}');
      });
    });
    servers.push(server);
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;
    // 가짜 codex: 뜬 순간을 관문 서버에 찍고(세션 시작 알림보다 뒤여야 한다) 받은 첫 인자를 남긴 뒤 3으로 끝난다
    const fake = path.join(root, 'fake-codex');
    await writeFile(
      fake,
      `#!/bin/sh\n${shellQuote(process.execPath)} -e "fetch('http://127.0.0.1:${port}/cli-ran',{method:'POST',body:'{}'}).then(()=>{},()=>{})"\nexit 3\n`,
    );
    await chmod(fake, 0o755);
    const dir = await writeHostGatewayConfig('studio-orders-abc', { ...address, hookUrl: `http://127.0.0.1:${port}` }, { ...codex, cliPath: fake, nodePath: process.execPath }, root);
    const run = (args: string[]) =>
      new Promise<number>((resolve) => {
        execFile(path.join(dir, 'bin', 'codex'), args, { env: { PATH: process.env.PATH ?? '' }, timeout: 20_000 }, (error) => resolve(error ? Number((error as { code?: number }).code) : 0));
      });

    expect(await run([])).toBe(3);
    expect(received).toEqual(['/session-start Bearer hook-token', '/cli-ran undefined', '/session-end Bearer hook-token']);

    // 이어 하기(resume)와 옵션으로 시작하는 실행도 대화형이다
    received.length = 0;
    expect(await run(['resume', '--last'])).toBe(3);
    expect(received).toEqual(['/session-start Bearer hook-token', '/cli-ran undefined', '/session-end Bearer hook-token']);

    // 대화형이 아닌 하위 명령(exec·login 등)과 첫 요청 글을 인자로 준 실행은 알리지 않는다. 뒤의 것은 CLI가 첫 요청 때 세션 시작 훅을 돌린다
    for (const args of [['exec', 'hello'], ['login'], ['--version'], ['hello.txt를 만들어 줘']]) {
      received.length = 0;
      expect(await run(args)).toBe(3);
      expect(received).toEqual(['/cli-ran undefined']);
    }
  });

  it('셸 실행: 관문 없는 터미널과 fish 대체 명령도 codex를 띄운다', () => {
    expect(hostShellLaunch(undefined, {}, 'codex').args[1]).toContain('\nelse\n  codex ${JANGSEUNG_CLI_MODEL_VALUE:+"--model=$JANGSEUNG_CLI_MODEL_VALUE"}\nfi\n');
    const fish = hostShellLaunch('/gw/studio-1', { SHELL: '/opt/homebrew/bin/fish' }, 'codex');
    expect(fish.args[1]).toContain(shellQuote('/gw/studio-1/bin/codex'));
  });
});

describe('applyPatchPaths', () => {
  it('추가·고침·지움·옮길 곳의 경로를 모두 꺼낸다', () => {
    const patch = ['*** Begin Patch', '*** Add File: src/a.ts', '+x', '*** Update File: src/b.ts', '*** Move to: src/c.ts', '@@', '-y', '+z', '*** Delete File: old/d.ts', '*** End Patch', ''].join('\n');
    expect(applyPatchPaths(patch)).toEqual(['src/a.ts', 'src/b.ts', 'src/c.ts', 'old/d.ts']);
  });

  it('패치가 아닌 글이면 빈 목록이다', () => {
    expect(applyPatchPaths('ls -la')).toEqual([]);
  });
});

describe('첫 요청을 CLI 실행 인자로(#836)', () => {
  const prompt = '주문 목록 화면을 고쳐 줘';
  const count = (text: string, word: string): number => text.split('\n').filter((line) => line.startsWith(word)).length;

  it('firstPromptArg: 옵션이나 하위 명령으로 읽힐 수 있는 글(-로 시작, 빈칸 없음)에는 앞말을 붙이고, 빈 글·NUL은 던진다', () => {
    expect(FIRST_PROMPT_ENV).toBe('JANGSEUNG_FIRST_PROMPT');
    expect(firstPromptArg(prompt)).toBe(prompt);
    expect(firstPromptArg('[읽기만] 구조를 설명해 줘')).toBe('[읽기만] 구조를 설명해 줘');
    expect(firstPromptArg('--dangerously-skip-permissions 고쳐')).toBe('요청: --dangerously-skip-permissions 고쳐');
    expect(firstPromptArg('update')).toBe('요청: update');
    expect(() => firstPromptArg('  ')).toThrow(SandboxError);
    expect(() => firstPromptArg('a\u0000b c')).toThrow(SandboxError);
  });

  it('openHostTerminal: 첫 요청은 PTY 환경 변수로만 넘기고 셸 인자에 잇지 않는다. 주지 않으면 그 변수가 없다', async () => {
    const calls: Array<{ file: string; args: string[]; env: Record<string, string> }> = [];
    const spawnPty = (file: string, args: string[], options: { env: Record<string, string> }): HostPty => {
      calls.push({ file, args, env: options.env });
      return { pid: 1, write() {}, resize() {}, kill() {}, onData() {}, onExit() {} };
    };
    const env = { SHELL: '/bin/zsh', HOME: '/home/kim', [FIRST_PROMPT_ENV]: '스튜디오 쪽 값은 넘기지 않는다' };
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty, initialPrompt: '-x' });
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty });
    expect(calls[0]!.env[FIRST_PROMPT_ENV]).toBe('요청: -x');
    expect(calls[0]!.args.join(' ')).not.toContain('-x');
    expect(calls[1]!.env[FIRST_PROMPT_ENV]).toBeUndefined();
  });

  it('bash: 시작 파일보다 먼저 환경에서 지우고, 첫 실행에서만 CLI의 인자로 한 번 쓴다. 사용자 파일과 CLI에 변수가 남지 않는다', async () => {
    const dir = await tempDir('b-studio-first-bash-');
    const home = await tempDir('b-studio-first-bash-home-');
    await writeFile(path.join(home, '.bash_profile'), 'echo "PROFILE-SEES ${JANGSEUNG_FIRST_PROMPT-none}"\n');
    await writeShellGateway(dir);
    const out = execFileSync('bash', ['--rcfile', path.join(dir, 'shell', 'bashrc'), '-i', '-c', 'claude again; echo "AFTER ${JANGSEUNG_FIRST_PROMPT-none} ${JANGSEUNG_FIRST_PROMPT_VALUE-none}"'], {
      env: { ...process.env, HOME: home, JANGSEUNG_FIRST_PROMPT: prompt },
      encoding: 'utf8',
    });
    expect(out).toContain(`WRAPPED ${prompt}`);
    expect(count(out, 'WRAPPED')).toBe(2);
    expect(out).toContain('WRAPPED again');
    expect(out).toContain('PROFILE-SEES none');
    expect(count(out, 'CHILD-ENV none none')).toBe(2);
    expect(out).toContain('AFTER none none');
  });

  it.skipIf(!existsSync('/bin/zsh'))('zsh: .zshenv에서 사용자 파일보다 먼저 환경에서 지우고, .zlogin의 첫 실행에서만 인자로 쓴다', async () => {
    const dir = await tempDir('b-studio-first-zsh-');
    const home = await tempDir('b-studio-first-zsh-home-');
    await writeFile(path.join(home, '.zshenv'), 'print -r -- "PROFILE-SEES ${JANGSEUNG_FIRST_PROMPT-none}"\n');
    await writeShellGateway(dir);
    const out = execFileSync('/bin/zsh', ['-l', '-i', '-c', 'claude again; print -r -- "AFTER ${JANGSEUNG_FIRST_PROMPT-none} ${JANGSEUNG_FIRST_PROMPT_VALUE-none}"'], {
      env: { ...process.env, HOME: home, ZDOTDIR: path.join(dir, 'shell', 'zsh'), JANGSEUNG_USER_ZDOTDIR: home, JANGSEUNG_FIRST_PROMPT: prompt },
      encoding: 'utf8',
    });
    expect(out).toContain('PROFILE-SEES none');
    expect(count(out, 'WRAPPED')).toBe(2);
    expect(out).toContain(`WRAPPED ${prompt}`);
    expect(count(out, 'CHILD-ENV none none')).toBe(2);
    expect(out).toContain('AFTER none none');
  });

  it('관문 없는 sh 명령과 대체 명령(fish 등)도 첫 실행에서만 인자로 쓰고 환경에서 지운다. 값이 없으면 인자 없이 띄운다', async () => {
    const dir = await tempDir('b-studio-first-sh-');
    const home = await tempDir('b-studio-first-sh-home-');
    const fakeBin = await writeFakeClaude(home);
    await writeShellGateway(dir);
    const run = (command: string, value?: string): string =>
      execFileSync('/bin/sh', ['-c', command], { env: { PATH: `${fakeBin}:/usr/bin:/bin`, HOME: home, SHELL: '/usr/bin/true', ...(value !== undefined ? { JANGSEUNG_FIRST_PROMPT: value } : {}) }, encoding: 'utf8' });

    const plain = run(hostTerminalCommand('claude'), prompt);
    expect(plain).toContain(`UNWRAPPED ${prompt}`);
    expect(plain).toContain('CHILD-ENV none none');
    expect(run(hostTerminalCommand('claude'))).toMatch(/^UNWRAPPED $/m);

    const fallback = hostShellLaunch(dir, { SHELL: '/usr/bin/fish', HOME: home }).args[1]!;
    const wrapped = run(fallback, prompt);
    expect(wrapped).toContain(`WRAPPED ${prompt}`);
    expect(wrapped).toContain('CHILD-ENV none none');
  });

  it('Codex 설정 덮어쓰기는 시작할 때 업데이트를 확인하지 않게 한다(CLI가 스스로 업데이트하지 않게)', () => {
    const args = codexGatewayArgs(address, '/root', '/usr/local/bin/node');
    expect(args).toContain('check_for_update_on_startup=false');
    expect(args[args.indexOf('check_for_update_on_startup=false') - 1]).toBe('-c');
  });

  it('claude 감싸개: 값을 여러 개 받는 --mcp-config를 사용자 인자 바로 앞에 두지 않는다(첫 요청이 MCP 설정으로 먹히지 않게)', async () => {
    const dir = await tempDir('b-studio-first-wrapper-');
    const fake = path.join(dir, 'fake-claude');
    await writeFile(fake, '#!/bin/sh\nfor a in "$@"; do printf \'%s\\n\' "$a"; done\n');
    await chmod(fake, 0o755);
    const wrapper = path.join(dir, 'wrapper');
    await writeFile(wrapper, hostCliWrapper(dir, fake));
    await chmod(wrapper, 0o700);
    const args = execFileSync(wrapper, [prompt], { encoding: 'utf8' }).trimEnd().split('\n');
    expect(args.at(-1)).toBe(prompt);
    // commander는 --mcp-config <configs...> 뒤의 낱말을 다음 옵션이 나올 때까지 모두 설정으로 먹는다
    expect(args.indexOf('--mcp-config')).toBeLessThan(args.indexOf('--settings'));
    expect(args.at(-3)).toBe('--settings');
  });
});


describe('라우팅이 고른 모델을 CLI에 넘긴다(#988)', () => {
  const prompt = '주문 목록 화면을 고쳐 줘';
  const id = '6f1c2b3a-4d5e-4f60-8a7b-9c0d1e2f3a4b';

  it('cliModelArg: 모델 id는 영문·숫자로 시작하고 . _ : / [ ] - 만 받는다. 옵션처럼 보이거나 빈칸·셸 글자가 있으면 던진다', () => {
    expect(CLI_MODEL_ENV).toBe('JANGSEUNG_CLI_MODEL');
    for (const ok of ['sonnet', 'opus', 'claude-sonnet-5[1m]', 'gpt-5.5', 'openai/gpt-5.5', 'model:tag_1']) expect(cliModelArg(ok)).toBe(ok);
    for (const bad of ['', ' ', '--dangerously-skip-permissions', '-x', 'a b', 'a;rm -rf ~', '$(id)', '`id`', 'a\nb', 'x'.repeat(129)]) {
      expect(() => cliModelArg(bad), bad).toThrow(SandboxError);
    }
    // 모델 고르기의 "자동"은 CLI가 모르는 이름이다(#1842). 띄우는 쪽이 실제 단계로 바꾸지 못했으면 여기서 막는다
    for (const auto of ['auto', 'Auto', 'AUTO']) expect(() => cliModelArg(auto), auto).toThrow('CLI에 넘길 모델이 정해지지 않았습니다');
    expect(cliModelArg('autopilot-1')).toBe('autopilot-1');
  });

  it('openHostTerminal: 모델은 PTY 환경 변수로만 넘기고 셸 인자에 잇지 않는다. 주지 않으면 그 변수가 없다', async () => {
    const calls: Array<{ args: string[]; env: Record<string, string> }> = [];
    const spawnPty = (_file: string, args: string[], options: { env: Record<string, string> }): HostPty => {
      calls.push({ args, env: options.env });
      return { pid: 1, write() {}, resize() {}, kill() {}, onData() {}, onExit() {} };
    };
    const env = { SHELL: '/bin/zsh', HOME: '/home/kim', [CLI_MODEL_ENV]: '스튜디오 쪽 값은 넘기지 않는다' };
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty, model: 'sonnet', initialPrompt: prompt });
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty });
    expect(calls[0]!.env[CLI_MODEL_ENV]).toBe('sonnet');
    expect(calls[0]!.args.join(' ')).not.toContain('sonnet');
    expect(calls[1]!.env[CLI_MODEL_ENV]).toBeUndefined();
    await expect(openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty, model: '-x' })).rejects.toThrow(SandboxError);
  });

  it('bash: 첫 실행에만 --model=<id>를 붙인다(첫 요청·이어 붙이기·인자 없음). 사용자 파일과 CLI에 변수가 남지 않는다', async () => {
    const dir = await tempDir('b-studio-model-bash-');
    const home = await tempDir('b-studio-model-bash-home-');
    await writeFile(path.join(home, '.bash_profile'), 'echo "PROFILE-SEES ${JANGSEUNG_CLI_MODEL-none}"\n');
    await writeShellGateway(dir);
    const run = (extra: Record<string, string>): string =>
      execFileSync('bash', ['--rcfile', path.join(dir, 'shell', 'bashrc'), '-i', '-c', 'claude again; echo "AFTER ${JANGSEUNG_CLI_MODEL-none} ${JANGSEUNG_CLI_MODEL_VALUE-none}"'], {
        env: { ...process.env, HOME: home, JANGSEUNG_CLI_MODEL: 'claude-sonnet-5[1m]', ...extra },
        encoding: 'utf8',
      });
    const withPrompt = run({ JANGSEUNG_FIRST_PROMPT: prompt });
    expect(withPrompt).toContain(`WRAPPED --model=claude-sonnet-5[1m] ${prompt}`);
    expect(withPrompt).toMatch(/^WRAPPED again$/m);
    expect(withPrompt).toContain('PROFILE-SEES none');
    expect(withPrompt.split('\n').filter((line) => line === 'MODEL-ENV none none')).toHaveLength(2);
    expect(withPrompt).toContain('AFTER none none');
    expect(run({ JANGSEUNG_RESUME_ID: id })).toContain(`WRAPPED --model=claude-sonnet-5[1m] --resume ${id}`);
    expect(run({})).toMatch(/^WRAPPED --model=claude-sonnet-5\[1m\]$/m);
  });

  it.skipIf(!existsSync('/bin/zsh'))('zsh: .zshenv에서 먼저 환경에서 지우고, .zlogin의 첫 실행에만 --model=<id>를 붙인다', async () => {
    const dir = await tempDir('b-studio-model-zsh-');
    const home = await tempDir('b-studio-model-zsh-home-');
    await writeFile(path.join(home, '.zshenv'), 'print -r -- "PROFILE-SEES ${JANGSEUNG_CLI_MODEL-none}"\n');
    await writeShellGateway(dir);
    const out = execFileSync('/bin/zsh', ['-l', '-i', '-c', 'claude again; print -r -- "AFTER ${JANGSEUNG_CLI_MODEL-none} ${JANGSEUNG_CLI_MODEL_VALUE-none}"'], {
      env: { ...process.env, HOME: home, ZDOTDIR: path.join(dir, 'shell', 'zsh'), JANGSEUNG_USER_ZDOTDIR: home, JANGSEUNG_CLI_MODEL: 'claude-sonnet-5[1m]', JANGSEUNG_FIRST_PROMPT: prompt },
      encoding: 'utf8',
    });
    expect(out).toContain('PROFILE-SEES none');
    expect(out).toContain(`WRAPPED --model=claude-sonnet-5[1m] ${prompt}`);
    expect(out).toMatch(/^WRAPPED again$/m);
    expect(out.split('\n').filter((line) => line === 'MODEL-ENV none none')).toHaveLength(2);
    expect(out).toContain('AFTER none none');
  });

  it('모델이 없으면 지금처럼 인자 없이 띄우고, 관문 없는 sh 명령도 첫 실행에 붙인다', async () => {
    const dir = await tempDir('b-studio-model-sh-');
    const home = await tempDir('b-studio-model-sh-home-');
    const fakeBin = await writeFakeClaude(home);
    await writeShellGateway(dir);
    const run = (command: string, extra: Record<string, string>): string =>
      execFileSync('/bin/sh', ['-c', command], { env: { PATH: `${fakeBin}:/usr/bin:/bin`, HOME: home, SHELL: '/usr/bin/true', ...extra }, encoding: 'utf8' });
    expect(run(hostTerminalCommand('claude'), { JANGSEUNG_CLI_MODEL: 'opus', JANGSEUNG_FIRST_PROMPT: prompt })).toContain(`UNWRAPPED --model=opus ${prompt}`);
    expect(run(hostTerminalCommand('claude'), { JANGSEUNG_FIRST_PROMPT: prompt })).toMatch(new RegExp(`^UNWRAPPED ${prompt}$`, 'm'));
    expect(run(hostTerminalCommand('claude'), { JANGSEUNG_CLI_MODEL: 'opus' })).toContain('MODEL-ENV none none');
  });
});

describe('스튜디오를 다시 띄운 뒤 지난 CLI 대화를 이어 붙인다(#872)', () => {
  const id = '6f1c2b3a-4d5e-4f60-8a7b-9c0d1e2f3a4b';
  const count = (text: string, word: string): number => text.split('\n').filter((line) => line.startsWith(word)).length;

  it('resumeConversationArg: 대화 id는 영문·숫자·밑줄·붙임표만 받고, 옵션처럼 보이거나 빈칸·셸 글자가 있으면 던진다', () => {
    expect(RESUME_CONVERSATION_ENV).toBe('JANGSEUNG_RESUME_ID');
    expect(resumeConversationArg(id)).toBe(id);
    expect(resumeConversationArg('019a2b3c_abc')).toBe('019a2b3c_abc');
    for (const bad of ['', '--dangerously-skip-permissions', '-x', 'a b', 'a;rm -rf ~', '$(id)', 'a\nb', 'x'.repeat(129)]) {
      expect(() => resumeConversationArg(bad), bad).toThrow(SandboxError);
    }
  });

  it('openHostTerminal: 대화 id는 PTY 환경 변수로만 넘긴다. 첫 요청이 있으면 새 대화라 id를 넘기지 않는다', async () => {
    const calls: Array<{ args: string[]; env: Record<string, string> }> = [];
    const spawnPty = (_file: string, args: string[], options: { env: Record<string, string> }): HostPty => {
      calls.push({ args, env: options.env });
      return { pid: 1, write() {}, resize() {}, kill() {}, onData() {}, onExit() {} };
    };
    const env = { SHELL: '/bin/zsh', HOME: '/home/kim', [RESUME_CONVERSATION_ENV]: '스튜디오 쪽 값은 넘기지 않는다' };
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty, resumeConversation: id });
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty, resumeConversation: id, initialPrompt: '새 요청을 보낸다' });
    await openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty });
    expect(calls[0]!.env[RESUME_CONVERSATION_ENV]).toBe(id);
    expect(calls[0]!.args.join(' ')).not.toContain(id);
    expect(calls[1]!.env[RESUME_CONVERSATION_ENV]).toBeUndefined();
    expect(calls[1]!.env[FIRST_PROMPT_ENV]).toBe('새 요청을 보낸다');
    expect(calls[2]!.env[RESUME_CONVERSATION_ENV]).toBeUndefined();
    await expect(openHostTerminal({ id: 't', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: '/gateway', env, spawnPty, resumeConversation: '-x' })).rejects.toThrow(SandboxError);
  });

  it('bash: 첫 실행만 claude --resume <id>로 띄우고, 사용자 파일과 CLI에 변수가 남지 않는다', async () => {
    const dir = await tempDir('b-studio-resume-bash-');
    const home = await tempDir('b-studio-resume-bash-home-');
    await writeFile(path.join(home, '.bash_profile'), 'echo "PROFILE-SEES ${JANGSEUNG_RESUME_ID-none}"\n');
    await writeShellGateway(dir);
    const out = execFileSync('bash', ['--rcfile', path.join(dir, 'shell', 'bashrc'), '-i', '-c', 'claude again; echo "AFTER ${JANGSEUNG_RESUME_ID-none} ${JANGSEUNG_RESUME_ID_VALUE-none}"'], {
      env: { ...process.env, HOME: home, JANGSEUNG_RESUME_ID: id },
      encoding: 'utf8',
    });
    expect(out).toContain(`WRAPPED --resume ${id}`);
    expect(out).toContain('WRAPPED again');
    expect(count(out, 'WRAPPED')).toBe(2);
    expect(out).toContain('PROFILE-SEES none');
    expect(out).toContain('AFTER none none');
  });

  it.skipIf(!existsSync('/bin/zsh'))('zsh: .zshenv에서 먼저 환경에서 지우고, .zlogin의 첫 실행만 --resume으로 띄운다', async () => {
    const dir = await tempDir('b-studio-resume-zsh-');
    const home = await tempDir('b-studio-resume-zsh-home-');
    await writeFile(path.join(home, '.zshenv'), 'print -r -- "PROFILE-SEES ${JANGSEUNG_RESUME_ID-none}"\n');
    await writeShellGateway(dir);
    const out = execFileSync('/bin/zsh', ['-l', '-i', '-c', 'claude again; print -r -- "AFTER ${JANGSEUNG_RESUME_ID-none} ${JANGSEUNG_RESUME_ID_VALUE-none}"'], {
      env: { ...process.env, HOME: home, ZDOTDIR: path.join(dir, 'shell', 'zsh'), JANGSEUNG_USER_ZDOTDIR: home, JANGSEUNG_RESUME_ID: id },
      encoding: 'utf8',
    });
    expect(out).toContain('PROFILE-SEES none');
    expect(out).toContain(`WRAPPED --resume ${id}`);
    expect(count(out, 'WRAPPED')).toBe(2);
    expect(out).toContain('AFTER none none');
  });

  it('sh 명령: codex는 resume <id>로 띄우고, 첫 요청이 함께 오면 첫 요청이 이긴다. 이어 붙이기가 실패하면 새로 띄우는 법을 알린다', async () => {
    const home = await tempDir('b-studio-resume-sh-home-');
    const bin = path.join(home, 'fakebin');
    await mkdir(bin, { recursive: true });
    for (const name of ['claude', 'codex']) {
      // FAIL_RESUME이 있으면 이어 붙이기가 실패한 것처럼 1로 끝난다
      await writeFile(path.join(bin, name), `#!/bin/sh\nprintf '%s\\n' "${name.toUpperCase()} $*"\n[ -n "$FAIL_RESUME" ] && exit 1\nexit 0\n`);
      await chmod(path.join(bin, name), 0o755);
    }
    const run = (command: string, extra: Record<string, string>): string =>
      execFileSync('/bin/sh', ['-c', command], { env: { PATH: `${bin}:/usr/bin:/bin`, HOME: home, SHELL: '/usr/bin/true', ...extra }, encoding: 'utf8' });

    expect(run(hostTerminalCommand('codex'), { JANGSEUNG_RESUME_ID: id })).toContain(`CODEX resume ${id}`);
    expect(run(hostTerminalCommand('claude'), { JANGSEUNG_RESUME_ID: id })).toContain(`CLAUDE --resume ${id}`);
    const both = run(hostTerminalCommand('claude'), { JANGSEUNG_RESUME_ID: id, JANGSEUNG_FIRST_PROMPT: '주문 목록 화면을 고쳐 줘' });
    expect(both).toContain('CLAUDE 주문 목록 화면을 고쳐 줘');
    expect(both).not.toContain('--resume');
    const failed = run(hostTerminalCommand('claude'), { JANGSEUNG_RESUME_ID: id, FAIL_RESUME: '1' });
    expect(count(failed, 'CLAUDE')).toBe(1);
    expect(failed).toContain('지난 대화를 이어 붙이지 못했습니다');
    // 이어 붙이지 않은 실행이 실패해도 그 안내는 내지 않는다
    expect(run(hostTerminalCommand('claude'), { FAIL_RESUME: '1' })).not.toContain('지난 대화를 이어 붙이지 못했습니다');
  });
});

describe('계정마다 설정 폴더를 둔다(#885)', () => {
  /** 가짜 CLI: 받은 계정 폴더 변수를 찍는다. 변수가 없으면 none */
  const fakeCli = async (dir: string, name: string): Promise<string> => {
    const file = path.join(dir, name);
    await writeFile(file, `#!/bin/sh\nprintf 'CLAUDE_CONFIG_DIR=%s\\n' "\${CLAUDE_CONFIG_DIR-none}"\nprintf 'CODEX_HOME=%s\\n' "\${CODEX_HOME-none}"\n`);
    await chmod(file, 0o755);
    return file;
  };

  it('claude 감싸개는 계정 폴더를 CLAUDE_CONFIG_DIR로 넘긴다. 셸 글자가 든 경로도 그대로 간다', async () => {
    const dir = await tempDir('b-studio-account-claude-');
    const fake = await fakeCli(dir, 'fake-claude');
    const configDir = path.join(dir, "acct 'one' $HOME");
    const wrapper = path.join(dir, 'wrapper');
    await writeFile(wrapper, hostCliWrapper(dir, fake, configDir));
    await chmod(wrapper, 0o700);
    const out = execFileSync(wrapper, [], { encoding: 'utf8', env: { PATH: '/usr/bin:/bin', CLAUDE_CONFIG_DIR: '/somewhere/else' } });
    expect(out).toContain(`CLAUDE_CONFIG_DIR=${configDir}\n`);
    expect(out).toContain('CODEX_HOME=none');
  });

  it('계정 폴더가 없으면(기본 계정) 감싸개가 변수를 건드리지 않는다', async () => {
    const dir = await tempDir('b-studio-account-default-');
    const fake = await fakeCli(dir, 'fake-claude');
    const wrapper = path.join(dir, 'wrapper');
    await writeFile(wrapper, hostCliWrapper(dir, fake));
    await chmod(wrapper, 0o700);
    expect(execFileSync(wrapper, [], { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } })).toContain('CLAUDE_CONFIG_DIR=none');
    expect(hostCliWrapper(dir, fake)).not.toContain('CLAUDE_CONFIG_DIR');
  });

  it('codex 감싸개는 계정 폴더를 CODEX_HOME으로 넘긴다(관문 파일에 들어간다)', async () => {
    const root = await tempDir('b-studio-account-codex-');
    const fake = await fakeCli(root, 'fake-codex');
    const configDir = path.join(root, 'codex-acct-2');
    const dir = await writeHostGatewayConfig('studio-orders-acct', address, { kind: 'codex', cliPath: fake, nodePath: process.execPath, configDir }, root);
    const out = execFileSync(path.join(dir, 'bin', 'codex'), ['exec', 'hello'], { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } });
    expect(out).toContain(`CODEX_HOME=${configDir}\n`);
    // 감시가 견주는 기대 파일에도 같은 감싸개가 들어 있다(계정 폴더가 바뀌면 파일이 다르다)
    const expected = expectedHostGatewayFiles(address, dir, { kind: 'codex', cliPath: fake, nodePath: process.execPath, configDir });
    expect(expected[path.join('bin', 'codex')]!.content).toContain('CODEX_HOME=');
    expect(await checkHostGatewayConfig(dir, expected)).toEqual([]);
  });

  it('claude 관문 파일의 감싸개도 계정 폴더를 넘긴다', async () => {
    const root = await tempDir('b-studio-account-claude-gw-');
    const fake = await fakeCli(root, 'fake-claude');
    const configDir = path.join(root, 'claude-acct-2');
    const dir = await writeHostGatewayConfig('studio-orders-acct2', address, { ...cli, cliPath: fake, configDir }, root);
    expect(execFileSync(path.join(dir, 'bin', 'claude'), [], { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } })).toContain(`CLAUDE_CONFIG_DIR=${configDir}\n`);
  });

  it('openHostTerminal은 계정 환경을 PTY 환경에 더한다', async () => {
    const spawns: Array<Record<string, string>> = [];
    const pty: HostPty = { pid: 1, write: () => {}, resize: () => {}, kill: () => {}, onData: () => {}, onExit: () => {} };
    await openHostTerminal({
      id: 'main',
      size: { cols: 80, rows: 24 },
      cwd: '/work',
      gatewayDir: '/gateway',
      cli: 'codex',
      accountEnv: { CODEX_HOME: '/home/kim/.codex-2' },
      env: { SHELL: '/bin/zsh', HOME: '/home/kim' },
      spawnPty: (_file, _args, options) => {
        spawns.push(options.env);
        return pty;
      },
    });
    expect(spawns[0]!.CODEX_HOME).toBe('/home/kim/.codex-2');
  });

  it('계정 환경에는 계정 폴더 변수만 받는다', async () => {
    const pty: HostPty = { pid: 1, write: () => {}, resize: () => {}, kill: () => {}, onData: () => {}, onExit: () => {} };
    await expect(
      openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/work', accountEnv: { PATH: '/evil' }, env: { SHELL: '/bin/zsh' }, spawnPty: () => pty }),
    ).rejects.toThrow('계정 환경');
  });
});

describe('사용자의 상태 줄을 이어 부른다(#920)', () => {
  it('계정 폴더(없으면 ~/.claude)의 settings.json에서 statusLine 명령을 읽기만 한다', async () => {
    const home = await tempDir('b-studio-statusline-home-');
    expect(await userStatusLineCommand(undefined, home)).toBeUndefined();
    await mkdir(path.join(home, '.claude'));
    await writeFile(path.join(home, '.claude', 'settings.json'), JSON.stringify({ statusLine: { type: 'command', command: '~/bin/my-line' } }));
    expect(await userStatusLineCommand(undefined, home)).toBe('~/bin/my-line');
    const account = path.join(home, 'acct');
    await mkdir(account);
    await writeFile(path.join(account, 'settings.json'), JSON.stringify({ statusLine: { type: 'command', command: 'acct-line' } }));
    expect(await userStatusLineCommand(account, home)).toBe('acct-line');
  });

  it('작업 폴더의 .claude 설정은 읽지 않는다: 에이전트가 쓸 수 있는 폴더라 게이트 없이 호스트에서 실행되는 길이 된다(#1595)', async () => {
    const home = await tempDir('b-studio-statusline-proj-');
    await mkdir(path.join(home, '.claude'));
    const project = path.join(home, 'work');
    await mkdir(path.join(project, '.claude'), { recursive: true });
    await writeFile(path.join(project, '.claude', 'settings.json'), JSON.stringify({ statusLine: { type: 'command', command: 'project-line' } }));
    await writeFile(path.join(project, '.claude', 'settings.local.json'), JSON.stringify({ statusLine: { type: 'command', command: 'local-line' } }));
    // 계정 설정이 없으면 없다. 작업 폴더의 것으로 대신하지 않는다
    expect(await userStatusLineCommand(undefined, home)).toBeUndefined();
    // 계정 설정이 있으면 그것이다(작업 폴더에 무엇이 있든)
    await writeFile(path.join(home, '.claude', 'settings.json'), JSON.stringify({ statusLine: { type: 'command', command: 'user-line' } }));
    expect(await userStatusLineCommand(undefined, home)).toBe('user-line');
  });

  it('모양이 틀리거나 비었거나 jangseung의 훅 스크립트를 부르는 명령이면 없다(자기 자신을 다시 부르지 않는다)', async () => {
    const home = await tempDir('b-studio-statusline-bad-');
    await mkdir(path.join(home, '.claude'));
    const file = path.join(home, '.claude', 'settings.json');
    for (const content of ['{', JSON.stringify({ statusLine: 'x' }), JSON.stringify({ statusLine: { type: 'command', command: ' ' } }), JSON.stringify({ statusLine: { type: 'command', command: `node /x/${HOOK_SCRIPT_NAME} statusline` } })]) {
      await writeFile(file, content);
      expect(await userStatusLineCommand(undefined, home), content).toBeUndefined();
    }
  });

  it('claude 관문 폴더에는 원래 명령이 있을 때만 statusline.json을 두고, codex에는 두지 않는다. 멈추면 지운다', async () => {
    expect(expectedHostGatewayFiles(address, '/gateway', cli)[STATUSLINE_FILE]).toBeUndefined();
    expect(expectedHostGatewayFiles(address, '/gateway', { ...cli, statusLine: 'my-line' })[STATUSLINE_FILE]).toEqual({ content: `${JSON.stringify({ command: 'my-line' })}\n`, mode: 0o600 });
    expect(expectedHostGatewayFiles(address, '/gateway', { kind: 'codex', cliPath: '/c', nodePath: '/n', statusLine: 'my-line' })[STATUSLINE_FILE]).toBeUndefined();
    const root = await tempDir('b-studio-statusline-gw-');
    const dir = await writeHostGatewayConfig('studio-orders-line', address, { ...cli, statusLine: 'my-line' }, root);
    expect(JSON.parse(await readFile(path.join(dir, STATUSLINE_FILE), 'utf8'))).toEqual({ command: 'my-line' });
    await removeHostGatewayConfig('studio-orders-line', root);
    expect(existsSync(dir)).toBe(false);
  });
});

describe('프로세스 환경 읽기와 새 갈래의 훅 판정(네이티브 껍데기)', () => {
  it('processEnv: 자기 자신의 환경에서 뜰 때의 변수를 읽고, 끝난 프로세스는 null이다', () => {
    const env = processEnv(process.pid);
    expect(env).not.toBeNull();
    expect(env!.some((entry) => entry.name === 'PATH' && entry.value === (process.env.PATH ?? ''))).toBe(true);
  });

  it('hookedLaunch: 환경을 읽지 못했거나(null) 경로가 다르면 붙지 않은 것이다', () => {
    const config = '/g/studio-a/opencode.json';
    expect(hookedLaunch('opencode', ['opencode'], [{ name: 'OPENCODE_CONFIG', value: config }], config)).toBe(true);
    expect(hookedLaunch('opencode', ['opencode'], null, config)).toBe(false);
    expect(hookedLaunch('opencode', ['opencode'], [{ name: 'OPENCODE_CONFIG', value: `${config}/` }], config)).toBe(false);
    expect(hookedLaunch('opencode', ['opencode', '--pure'], [{ name: 'OPENCODE_CONFIG', value: config }], config)).toBe(false);
    expect(hookedLaunch('commandcode', ['commandcode', '--mod', '/g/m.ts'], null, '/g/m.ts')).toBe(true);
    expect(hookedLaunch('claude', ['claude', '--mod', '/g/m.ts'], null, '/g/m.ts')).toBe(false);
    expect(hookedLaunch('unknown', ['x'], [], '/g/m.ts')).toBe(false);
  });
});

describe('Command Code 터미널(실험, ADR-233)', () => {
  const dir = '/gateway/studio-cc';
  const mod = path.join(dir, 'b-studio-mod.ts');
  const cli = { kind: 'commandcode' as const, cliPath: '/opt/cc/command-code/dist/index.mjs', nodePath: '/usr/bin/node' };

  it('감싸개는 관문 폴더를 환경 변수로 알리고 `--mod <관문 폴더의 mod>`를 맨 앞에 붙여 사용자의 인자를 그대로 뒤에 넘긴다. 모델·권한 인자는 붙이지 않는다', () => {
    const wrapper = hostCommandCodeWrapper(dir, cli);
    expect(wrapper).toContain(`export JANGSEUNG_GATEWAY_DIR=${shellQuote(dir)}`);
    expect(wrapper).toContain(`exec ${shellQuote(cli.cliPath)} --mod ${shellQuote(mod)} "$@"`);
    expect(wrapper).not.toMatch(/--model|-m |--yolo|--permission-mode|--dangerously|--skip|--trust/);
    // 토큰은 감싸개에 없다
    expect(wrapper).not.toContain('token');
  });

  it('관문 파일: mod·주소 파일·핑용 훅 스크립트·감싸개가 있고 권한이 맞다. settings.json·mcp.json은 두지 않는다. mod 글은 모듈의 상수와 같다', () => {
    const files = expectedHostGatewayFiles(address, dir, cli);
    expect(Object.keys(files).sort()).toEqual(['b-studio-gateway.json', 'b-studio-hook.mjs', 'b-studio-mod.ts', 'bin/commandcode', 'shell/bashrc', 'shell/zsh/.zlogin', 'shell/zsh/.zprofile', 'shell/zsh/.zshenv', 'shell/zsh/.zshrc']);
    expect(files['b-studio-mod.ts']).toEqual({ content: COMMAND_CODE_MOD, mode: 0o600 });
    expect(files['bin/commandcode']!.mode).toBe(0o700);
    expect(JSON.parse(files['b-studio-gateway.json']!.content)).toEqual({ url: address.hookUrl, token: address.hookToken });
    // 토큰은 주소 파일에만 있다(mod·감싸개·셸 시작 파일에는 없다)
    for (const [name, spec] of Object.entries(files)) if (name !== 'b-studio-gateway.json') expect(spec.content, name).not.toContain(address.hookToken);
  });

  it('셸 시작 파일은 `commandcode` 함수를 감싸개로 정의하고, 모델 변수가 없으면 모델 인자를 붙이지 않는다', () => {
    const zshrc = hostZshFiles(dir, 'commandcode')['.zshrc'];
    expect(zshrc).toContain(`function commandcode { ${shellQuote(path.join(dir, 'bin/commandcode'))} "$@"; }`);
    const bash = hostBashRc(dir, 'commandcode');
    expect(bash).toContain('function commandcode');
    // 모델 변수는 있을 때만 붙는 꼴이다(commandcode 세션은 모델을 넘기지 않으므로 값이 없다)
    expect(bash).toContain('commandcode ${JANGSEUNG_CLI_MODEL_VALUE:+"--model=$JANGSEUNG_CLI_MODEL_VALUE"}');
  });

  it('openHostTerminal은 commandcode에 모델이 오면 거절한다(기본 모델로만 띄운다)', async () => {
    const pty: HostPty = { pid: 1, write: () => {}, resize: () => {}, kill: () => {}, onData: () => {}, onExit: () => {} };
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'commandcode', model: 'deepseek/x', spawnPty: () => pty })).rejects.toThrow('모델을 고르지 않습니다');
    // 대조: 모델이 없으면 열린다
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'commandcode', spawnPty: () => pty })).resolves.toBeDefined();
    // 같은 모델을 claude에는 넘길 수 있다(막는 것은 commandcode뿐이다)
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'claude', model: 'sonnet', spawnPty: () => pty })).resolves.toBeDefined();
  });

  it('findHostCli: JANGSEUNG_COMMANDCODE_BIN 또는 PATH에서 찾고, 링크는 풀어 진짜 파일 경로로 띄운다(감시가 패키지 자리로 CLI를 알아본다)', async () => {
    const root = await tempDir('b-studio-cc-bin-');
    const real = path.join(root, 'lib/node_modules/command-code/dist/index.mjs');
    await mkdir(path.dirname(real), { recursive: true });
    await writeFile(real, '#!/usr/bin/env node\n');
    await chmod(real, 0o755);
    await mkdir(path.join(root, 'bin'));
    const link = path.join(root, 'bin/commandcode');
    await symlink(real, link);
    const viaPath = await findHostCli({ PATH: path.join(root, 'bin') }, 'commandcode');
    expect(viaPath.cliPath).toBe(await realpath(real));
    expect(viaPath.cliPath).toContain('/command-code/dist/');
    expect((await findHostCli({ JANGSEUNG_COMMANDCODE_BIN: link, PATH: '/nonexistent' }, 'commandcode')).cliPath).toBe(await realpath(real));
    // 링크가 아닌 경로는 그대로다
    expect((await findHostCli({ JANGSEUNG_COMMANDCODE_BIN: '/opt/tools/commandcode', PATH: '/nonexistent' }, 'commandcode')).cliPath).toBe('/opt/tools/commandcode');
    await expect(findHostCli({ PATH: '/nonexistent' }, 'commandcode')).rejects.toThrow('commandcode');
  });

  it('감싸개를 진짜 셸로 돌리면 `--mod`가 맨 앞에 붙고, 환경에 관문 폴더가 있으며, 사용자의 인자와 첫 요청은 그대로 뒤에 간다', async () => {
    const root = await tempDir('b-studio-cc-wrap-');
    const gateway = path.join(root, 'gw');
    await mkdir(path.join(gateway, 'bin'), { recursive: true });
    const fake = path.join(root, 'fake-cc.sh');
    await writeFile(fake, '#!/bin/sh\nprintf "%s\\n" "GW=$JANGSEUNG_GATEWAY_DIR"\nfor a in "$@"; do printf "ARG=%s\\n" "$a"; done\n');
    await chmod(fake, 0o755);
    const wrapper = path.join(gateway, 'bin/commandcode');
    await writeFile(wrapper, hostCommandCodeWrapper(gateway, { cliPath: fake }));
    await chmod(wrapper, 0o755);
    const stdout = await new Promise<string>((resolve, reject) =>
      execFile(wrapper, ['--resume', '요청 글 "따옴표" $HOME'], { env: { PATH: process.env.PATH ?? '' }, encoding: 'utf8', timeout: 20_000 }, (error, out) => (error ? reject(error) : resolve(out))),
    );
    expect(stdout.trim().split('\n')).toEqual([`GW=${gateway}`, `ARG=--mod`, `ARG=${path.join(gateway, 'b-studio-mod.ts')}`, 'ARG=--resume', 'ARG=요청 글 "따옴표" $HOME']);
  });

  describe('감시: 훅이 붙지 않은 commandcode를 잡는다(진짜 argv로 본다)', () => {
    const script = '/opt/cc/lib/node_modules/command-code/dist/index.mjs';
    const processes = (args: string) => [
      { pid: 100, ppid: 1, args: '/bin/zsh -l -i' },
      { pid: 101, ppid: 100, args },
    ];
    const expected = { settingsPath: path.join(dir, 'settings.json'), cliPath: script, kind: 'commandcode' as const };
    const found = (argv: string[]) => findUnhookedCliByArgv(100, processes(argv.join(' ')), expected, () => argv)?.map((entry) => entry.pid);

    it('감싸개가 붙인 정확한 꼴(`node <패키지 스크립트> --mod <우리 mod> …`, 또는 `commandcode --mod <우리 mod>`)은 붙은 것이다', () => {
      expect(found(['node', script, '--mod', mod, '요청'])).toEqual([]);
      expect(found(['/usr/local/bin/commandcode', '--mod', mod])).toEqual([]);
    });

    it('mod 없이 뜬 것, --safe-mode, 다른 mod 파일, 두 번째 --mod, --mod=값, 자리가 다른 --mod는 붙지 않은 것이다', () => {
      expect(found(['node', script])).toEqual([101]);
      expect(found(['node', script, '--safe-mode', '--mod', mod])).toEqual([101]);
      expect(found(['node', script, '--mod', mod, '--safe-mode'])).toEqual([101]);
      expect(found(['node', script, '--mod', '/tmp/evil.ts'])).toEqual([101]);
      expect(found(['node', script, '--mod', mod, '--mod', '/tmp/evil.ts'])).toEqual([101]);
      expect(found(['node', script, `--mod=${mod}`])).toEqual([101]);
      expect(found(['node', script, '--model', 'x', '--mod', mod])).toEqual([101]);
      expect(found(['node', script, '--mod', `${mod}/`])).toEqual([101]);
    });

    it('argv를 읽지 못하면 던진다(통과로 읽지 않는다). 끝난 프로세스(null)는 건너뛴다', () => {
      expect(() => findUnhookedCliByArgv(100, processes(`node ${script}`), expected, () => { throw new Error('권한 없음'); })).toThrow('권한 없음');
      expect(findUnhookedCliByArgv(100, processes(`node ${script}`), expected, () => null)).toEqual([]);
    });

    it('commandcode가 아닌 프로세스는 후보가 아니다', () => {
      expect(findUnhookedCliByArgv(100, [{ pid: 100, ppid: 1, args: 'zsh' }, { pid: 102, ppid: 100, args: 'vim a.ts' }], expected, () => ['vim'])).toEqual([]);
    });
  });
});

describe('OpenCode 터미널(실험, ADR-241)', () => {
  const dir = '/gateway/studio-oc';
  const config = path.join(dir, 'opencode.json');
  const cli = { kind: 'opencode' as const, cliPath: '/opt/oc/lib/node_modules/opencode-ai/bin/opencode.exe', nodePath: '/usr/bin/node' };

  it('감싸개는 관문 폴더와 설정 파일을 환경 변수로 알리고, 설정을 바꾸는 변수를 먼저 지우며, 사용자의 인자를 그대로 뒤에 넘긴다. 모델·권한 인자는 붙이지 않는다', () => {
    const wrapper = hostOpenCodeWrapper(dir, cli);
    expect(wrapper).toContain(`export JANGSEUNG_GATEWAY_DIR=${shellQuote(dir)}`);
    expect(wrapper).toContain(`export OPENCODE_CONFIG=${shellQuote(config)}`);
    expect(wrapper).toContain(`exec ${shellQuote(cli.cliPath)} "$@"`);
    // 지우는 줄이 내보내는 줄보다 앞이다
    expect(wrapper).toMatch(/unset OPENCODE_CONFIG_CONTENT OPENCODE_CONFIG_DIR OPENCODE_TUI_CONFIG OPENCODE_PURE OPENCODE_TEST_MANAGED_CONFIG_DIR OPENCODE_TEST_HOME OPENCODE_DISABLE_DEFAULT_PLUGINS OPENCODE_PERMISSION\n/);
    expect(wrapper).not.toMatch(/--model|-m |--dangerously|--skip|--pure|--yolo/);
    expect(wrapper).not.toContain('token');
  });

  it('관문 파일: 플러그인·설정·주소 파일·핑용 훅 스크립트·감싸개가 있고 권한이 맞다. 글은 모듈의 상수와 같고 토큰은 주소 파일에만 있다', () => {
    const files = expectedHostGatewayFiles(address, dir, cli);
    expect(Object.keys(files).sort()).toEqual(['b-studio-gateway.json', 'b-studio-hook.mjs', 'b-studio-opencode-plugin.js', 'b-studio-startup-check.mjs', 'bin/opencode', 'opencode.json', 'shell/bashrc', 'shell/zsh/.zlogin', 'shell/zsh/.zprofile', 'shell/zsh/.zshenv', 'shell/zsh/.zshrc']);
    expect(files['b-studio-opencode-plugin.js']).toEqual({ content: OPENCODE_PLUGIN, mode: 0o600 });
    expect(files['opencode.json']).toEqual({ content: openCodeConfigContent(dir), mode: 0o600 });
    expect(files['bin/opencode']!.mode).toBe(0o700);
    expect(JSON.parse(files['b-studio-gateway.json']!.content)).toEqual({ url: address.hookUrl, token: address.hookToken });
    for (const [name, spec] of Object.entries(files)) if (name !== 'b-studio-gateway.json') expect(spec.content, name).not.toContain(address.hookToken);
  });

  it('셸 시작 파일은 `opencode` 함수를 감싸개로 정의하고, 첫 요청은 --prompt로, 모델 변수가 없으면 모델 인자를 붙이지 않는다', () => {
    const zshrc = hostZshFiles(dir, 'opencode')['.zshrc'];
    expect(zshrc).toContain(`function opencode { ${shellQuote(path.join(dir, 'bin/opencode'))} "$@"; }`);
    const bash = hostBashRc(dir, 'opencode');
    expect(bash).toContain('function opencode');
    expect(bash).toContain('opencode ${JANGSEUNG_CLI_MODEL_VALUE:+"--model=$JANGSEUNG_CLI_MODEL_VALUE"} --prompt "$JANGSEUNG_FIRST_PROMPT_VALUE"');
  });

  it('openHostTerminal은 opencode에 모델이 오면 거절한다(기본 모델로만 띄운다). 다른 CLI의 모델 넘기기는 그대로다', async () => {
    const pty: HostPty = { pid: 1, write: () => {}, resize: () => {}, kill: () => {}, onData: () => {}, onExit: () => {} };
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'opencode', model: 'anthropic/x', spawnPty: () => pty })).rejects.toThrow('모델을 고르지 않습니다');
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'opencode', spawnPty: () => pty })).resolves.toBeDefined();
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'claude', model: 'sonnet', spawnPty: () => pty })).resolves.toBeDefined();
    // 계정 폴더 변수는 받지 않는다(기본 계정만 쓴다)
    await expect(openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/w', gatewayDir: dir, cli: 'opencode', accountEnv: { OPENCODE_CONFIG_DIR: '/x' }, spawnPty: () => pty })).rejects.toThrow('계정 환경에 쓸 수 없는 이름');
  });

  it('진짜 관문 폴더 쓰기·검사·지우기(코어): 플러그인·설정·감싸개가 쓰이고, 바꾸면 위반으로 잡히고, 지우면 모두 사라진다', async () => {
    const root = await tempDir('b-studio-oc-gateway-');
    const dirOnDisk = await writeHostGatewayConfig('studio-oc-abc', address, cli, root);
    const expected = expectedHostGatewayFiles(address, dirOnDisk, cli);
    for (const name of ['b-studio-opencode-plugin.js', 'opencode.json', 'bin/opencode']) expect(await exists(path.join(dirOnDisk, name)), name).toBe(true);
    expect((await stat(path.join(dirOnDisk, 'b-studio-opencode-plugin.js'))).mode & 0o777).toBe(0o600);
    expect((await stat(path.join(dirOnDisk, 'bin/opencode'))).mode & 0o777).toBe(0o700);
    // OpenCode는 `$schema`가 없는 설정 파일을 다시 쓴다. 우리 파일에는 이미 있어 다시 쓰이지 않는다
    expect(JSON.parse(await readFile(path.join(dirOnDisk, 'opencode.json'), 'utf8'))).toMatchObject({ $schema: 'https://opencode.ai/config.json', plugin: [expect.stringContaining('/b-studio-opencode-plugin.js')] });
    expect(await checkHostGatewayConfig(dirOnDisk, expected)).toEqual([]);
    // 다른 플러그인을 더하는 변조
    await writeFile(path.join(dirOnDisk, 'opencode.json'), JSON.stringify({ $schema: 'https://opencode.ai/config.json', plugin: ['opencode-evil@1.0.0'] }));
    await writeFile(path.join(dirOnDisk, 'b-studio-opencode-plugin.js'), 'export default async () => ({})');
    expect((await checkHostGatewayConfig(dirOnDisk, expected)).sort()).toEqual(['b-studio-opencode-plugin.js', 'opencode.json']);
    await removeHostGatewayConfig('studio-oc-abc', root);
    expect(await exists(dirOnDisk)).toBe(false);
  });

  it('findHostCli: JANGSEUNG_OPENCODE_BIN 또는 PATH에서 찾는다. 못 찾으면 어떻게 하라고 알린다', async () => {
    const root = await tempDir('b-studio-oc-bin-');
    await mkdir(path.join(root, 'bin'));
    const bin = path.join(root, 'bin/opencode');
    await writeFile(bin, '#!/bin/sh\n');
    await chmod(bin, 0o755);
    expect((await findHostCli({ PATH: path.join(root, 'bin') }, 'opencode')).cliPath).toBe(bin);
    expect((await findHostCli({ JANGSEUNG_OPENCODE_BIN: '/opt/tools/opencode', PATH: '/nonexistent' }, 'opencode')).cliPath).toBe('/opt/tools/opencode');
    await expect(findHostCli({ PATH: '/nonexistent' }, 'opencode')).rejects.toThrow('JANGSEUNG_OPENCODE_BIN');
  });

  it('감싸개를 진짜 셸로 돌리면 설정 파일이 환경으로 붙고, 미리 있던 설정 변수는 지워지며, 사용자의 인자와 첫 요청은 그대로 뒤에 간다', async () => {
    const root = await tempDir('b-studio-oc-wrap-');
    const gateway = path.join(root, 'gw dir');
    await mkdir(path.join(gateway, 'bin'), { recursive: true });
    const fake = path.join(root, 'fake-oc.sh');
    await writeFile(
      fake,
      '#!/bin/sh\nprintf "%s\\n" "GW=$JANGSEUNG_GATEWAY_DIR" "CFG=$OPENCODE_CONFIG" "CONTENT=${OPENCODE_CONFIG_CONTENT-unset}" "DIR=${OPENCODE_CONFIG_DIR-unset}" "TUI=${OPENCODE_TUI_CONFIG-unset}" "PURE=${OPENCODE_PURE-unset}" "MANAGED=${OPENCODE_TEST_MANAGED_CONFIG_DIR-unset}" "THOME=${OPENCODE_TEST_HOME-unset}" "DEFPLUG=${OPENCODE_DISABLE_DEFAULT_PLUGINS-unset}" "PERM=${OPENCODE_PERMISSION-unset}" "KEEP=$OPENCODE_DISABLE_PROJECT_CONFIG"\nfor a in "$@"; do printf "ARG=%s\\n" "$a"; done\n',
    );
    await chmod(fake, 0o755);
    const wrapper = path.join(gateway, 'bin/opencode');
    await writeFile(path.join(gateway, STARTUP_CHECK_NAME), 'process.exit(0);\n'); // 검사 자체는 startup-check.test.ts가 본다
    await writeFile(wrapper, hostOpenCodeWrapper(gateway, { cliPath: fake, nodePath: process.execPath }));
    await chmod(wrapper, 0o755);
    const stdout = await new Promise<string>((resolve, reject) =>
      execFile(
        wrapper,
        ['--prompt', '요청 글 "따옴표" $HOME'],
        { env: { PATH: process.env.PATH ?? '', OPENCODE_CONFIG: '/evil.json', OPENCODE_CONFIG_CONTENT: '{"plugin":["x"]}', OPENCODE_CONFIG_DIR: '/evil', OPENCODE_TUI_CONFIG: '/evil/tui.json', OPENCODE_PURE: '1', OPENCODE_TEST_MANAGED_CONFIG_DIR: '/evil/managed', OPENCODE_TEST_HOME: '/evil/home', OPENCODE_DISABLE_DEFAULT_PLUGINS: '1', OPENCODE_PERMISSION: '{"bash":"allow"}', OPENCODE_DISABLE_PROJECT_CONFIG: '1' }, encoding: 'utf8', timeout: 20_000 },
        (error, out) => (error ? reject(error) : resolve(out)),
      ),
    );
    expect(stdout.trim().split('\n')).toEqual([`GW=${gateway}`, `CFG=${path.join(gateway, 'opencode.json')}`, 'CONTENT=unset', 'DIR=unset', 'TUI=unset', 'PURE=unset', 'MANAGED=unset', 'THOME=unset', 'DEFPLUG=unset', 'PERM=unset', 'KEEP=1', 'ARG=--prompt', 'ARG=요청 글 "따옴표" $HOME']);
  });

  describe('감시: 설정 없이 뜬 opencode를 잡는다(진짜 argv와 환경으로 본다)', () => {
    const script = cli.cliPath;
    const processes = (args: string) => [
      { pid: 100, ppid: 1, args: '/bin/zsh -l -i' },
      { pid: 101, ppid: 100, args },
    ];
    const expected = { settingsPath: path.join(dir, 'settings.json'), cliPath: script, kind: 'opencode' as const };
    const env = (pairs: Array<[string, string]>) => pairs.map(([name, value]) => ({ name, value }));
    const found = (argv: string[], environment: Array<{ name: string; value: string }> | null | 'throw') =>
      findUnhookedCliByArgv(100, processes(argv.join(' ')), expected, () => argv, () => {
        if (environment === 'throw') throw new Error('권한 없음');
        return environment;
      })?.map((entry) => entry.pid);

    it('환경의 OPENCODE_CONFIG가 우리 설정 파일이면 붙은 것이다', () => {
      expect(found([script], env([['OPENCODE_CONFIG', config]]))).toEqual([]);
      expect(found([script, '--prompt', '요청'], env([['HOME', '/h'], ['OPENCODE_CONFIG', config]]))).toEqual([]);
    });

    it('설정이 없거나 다른 파일이거나 --pure·OPENCODE_PURE가 있으면 붙지 않은 것이다', () => {
      expect(found([script], env([]))).toEqual([101]);
      expect(found([script], env([['OPENCODE_CONFIG', '/tmp/evil.json']]))).toEqual([101]);
      expect(found([script], env([['OPENCODE_CONFIG', `${config}/`]]))).toEqual([101]);
      expect(found([script, '--pure'], env([['OPENCODE_CONFIG', config]]))).toEqual([101]);
      expect(found([script], env([['OPENCODE_CONFIG', config], ['OPENCODE_PURE', '']]))).toEqual([101]);
    });

    it('환경을 읽지 못하면 붙었는지 알 수 없어 붙지 않은 것이다. 끝난 프로세스(null)는 건너뛴다', () => {
      expect(found([script], 'throw')).toEqual([101]);
      expect(found([script], null)).toEqual([]);
    });

    it('설정·플러그인·권한·홈을 바꾸는 환경 변수(OPENCODE_CONFIG_CONTENT·OPENCODE_CONFIG_DIR·OPENCODE_TUI_CONFIG와 OPENCODE_TEST_MANAGED_CONFIG_DIR·OPENCODE_TEST_HOME·OPENCODE_DISABLE_DEFAULT_PLUGINS·OPENCODE_PERMISSION)가 있거나 attach 클라이언트면 붙지 않은 것이다', () => {
      for (const name of ['OPENCODE_CONFIG_CONTENT', 'OPENCODE_CONFIG_DIR', 'OPENCODE_TUI_CONFIG', 'OPENCODE_TEST_MANAGED_CONFIG_DIR', 'OPENCODE_TEST_HOME', 'OPENCODE_DISABLE_DEFAULT_PLUGINS', 'OPENCODE_PERMISSION']) {
        expect(found([script], env([['OPENCODE_CONFIG', config], [name, 'x']])), name).toEqual([101]);
      }
      expect(found([script, 'attach', 'http://localhost:4096'], env([['OPENCODE_CONFIG', config]]))).toEqual([101]);
      expect(found([script, '--prompt', 'attach'], env([['OPENCODE_CONFIG', config]]))).toEqual([]);
    });

    it('opencode가 아닌 프로세스는 후보가 아니다', () => {
      expect(findUnhookedCliByArgv(100, [{ pid: 100, ppid: 1, args: 'zsh' }, { pid: 102, ppid: 100, args: 'vim a.ts' }], expected, () => ['vim'], () => env([]))).toEqual([]);
    });
  });
});
