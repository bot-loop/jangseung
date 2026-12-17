import { describe, expect, it } from 'vitest';
import { hostForeground, openHostTerminal, type HostPty } from './host-terminal';

/**
 * 터미널의 앞(전경) 프로세스가 우리 설정으로 뜬 claude인가(#1873). CLI 시작 창에 키를 보내도 되는 근거라 여는 쪽이고 좁게 맞춘다:
 * 셸이거나, 모르거나, 다른 프로그램이면 cli가 아니다
 */

const settingsPath = '/g/settings.json';
const mcpPath = '/g/mcp.json';
const hooked = ['/usr/local/bin/claude', '--mcp-config', mcpPath, '--settings', settingsPath, '주문 화면 고쳐 줘'];
const argvOf = (table: Record<number, string[] | null>) => (pid: number) => (pid in table ? table[pid]! : null);

describe('hostForeground', () => {
  it('앞 그룹의 대표가 감싸개가 붙인 자리 그대로 뜬 claude면 cli(네이티브 실행 파일·node로 띄운 스크립트 둘 다)', () => {
    expect(hostForeground({ shellPid: 100, group: 200, settingsPath, readArgv: argvOf({ 200: hooked }) })).toBe('cli');
    const node = ['/usr/local/bin/node', '/opt/lib/node_modules/@anthropic-ai/claude-code/cli.js', '--mcp-config', mcpPath, '--settings', settingsPath];
    expect(hostForeground({ shellPid: 100, group: 200, settingsPath, readArgv: argvOf({ 200: node }) })).toBe('cli');
  });

  it('작업 제어를 하는 셸(zsh)로 띄운 터미널에서 앞 그룹이 셸이면 shell(CLI가 끝났다). argv를 읽지도 않는다', () => {
    let read = 0;
    expect(
      hostForeground({
        shellPid: 100,
        group: 100,
        settingsPath,
        jobControl: true,
        readArgv: () => {
          read += 1;
          return hooked;
        },
      }),
    ).toBe('shell');
    expect(read).toBe(0);
  });

  it('작업 제어 없이 띄운 셸(bash --rcfile, /bin/sh -c)에서 앞 그룹이 셸이면 unknown: CLI가 떠 있어도 셸 그룹에서 돈다(#1873)', () => {
    expect(hostForeground({ shellPid: 100, group: 100, settingsPath, readArgv: () => hooked })).toBe('unknown');
    expect(hostForeground({ shellPid: 100, group: 100, settingsPath, jobControl: false, readArgv: () => hooked })).toBe('unknown');
  });

  it('셸 pid나 앞 그룹을 모르거나 2보다 작으면 unknown', () => {
    const readArgv = argvOf({ 200: hooked, 1: hooked, 0: hooked });
    expect(hostForeground({ shellPid: undefined, group: 200, settingsPath, readArgv })).toBe('unknown');
    expect(hostForeground({ shellPid: 100, group: undefined, settingsPath, readArgv })).toBe('unknown');
    expect(hostForeground({ shellPid: 100, group: 1, settingsPath, readArgv })).toBe('unknown');
    expect(hostForeground({ shellPid: 100, group: 0, settingsPath, readArgv })).toBe('unknown');
    expect(hostForeground({ shellPid: 1, group: 200, settingsPath, readArgv })).toBe('unknown');
    expect(hostForeground({ shellPid: 100, group: 200.5, settingsPath, readArgv })).toBe('unknown');
  });

  it('argv를 읽지 못하면 unknown, 대표가 끝났으면 other', () => {
    const throwing = () => {
      throw new Error('권한 없음');
    };
    expect(hostForeground({ shellPid: 100, group: 200, settingsPath, readArgv: throwing })).toBe('unknown');
    expect(hostForeground({ shellPid: 100, group: 200, settingsPath, readArgv: argvOf({}) })).toBe('other');
  });

  it('우리 설정이 붙지 않은 프로그램은 other: 시작 파일이 띄운 tmux, 훅 없는 claude, 요청 글 안의 --settings, 덧붙인 --settings, 다른 관문의 설정', () => {
    const cases: string[][] = [
      ['tmux', 'new-session'],
      ['/usr/local/bin/claude', '주문 화면 고쳐 줘'],
      ['/usr/local/bin/claude', `--mcp-config ${mcpPath} --settings ${settingsPath}`],
      [...hooked, '--settings', '/tmp/other.json'],
      ['/usr/local/bin/claude', '--mcp-config', '/other/mcp.json', '--settings', '/other/settings.json'],
      ['/bin/sh', '/g/bin/claude', '요청'],
    ];
    for (const argv of cases) expect(hostForeground({ shellPid: 100, group: 200, settingsPath, readArgv: argvOf({ 200: argv }) }), argv.join(' ')).toBe('other');
  });
});

describe('openHostTerminal의 shellJobControl(#1873)', () => {
  const spawnPty = () => ({ pid: 100, write: () => {}, resize: () => {}, kill: () => {}, onData: () => {}, onExit: () => {} });
  const open = (gatewayDir: string | undefined, shell: string | undefined) =>
    openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/work', ...(gatewayDir ? { gatewayDir } : {}), env: { HOME: '/home/u', ...(shell ? { SHELL: shell } : {}) }, spawnPty });

  it('관문 폴더로 zsh를 띄웠을 때만 참이다(.zlogin에서 띄운 CLI가 자기 작업 그룹을 갖는다)', async () => {
    expect((await open('/g', '/bin/zsh')).shellJobControl).toBe(true);
    expect((await open('/g', '/usr/local/bin/zsh')).shellJobControl).toBe(true);
  });

  it('bash(--rcfile)·fish 등(/bin/sh -c)·SHELL 없음·관문 없이 연 터미널은 거짓이다', async () => {
    expect((await open('/g', '/bin/bash')).shellJobControl).toBe(false);
    expect((await open('/g', '/opt/homebrew/bin/fish')).shellJobControl).toBe(false);
    expect((await open('/g', undefined)).shellJobControl).toBe(false);
    expect((await open('/g', 'zsh')).shellJobControl).toBe(false);
    expect((await open(undefined, '/bin/zsh')).shellJobControl).toBe(false);
  });
});

describe('openHostTerminal의 foregroundPgid', () => {
  const pty = (extra: Partial<HostPty>) => {
    let exit: ((event: { exitCode: number }) => void) | undefined;
    const value: HostPty = { pid: 100, write: () => {}, resize: () => {}, kill: () => {}, onData: () => {}, onExit: (listener) => void (exit = listener), ...extra };
    return { value, exit: () => exit!({ exitCode: 0 }) };
  };

  it('가상 터미널이 주는 앞 그룹을 그대로 준다. 끝난 뒤에는 모른다(번호가 다른 프로세스에 다시 쓰였을 수 있다)', async () => {
    const fake = pty({ foregroundPgid: () => 200 });
    const terminal = await openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/work', spawnPty: () => fake.value });
    expect(terminal.foregroundPgid()).toBe(200);
    terminal.onExit(() => {});
    fake.exit();
    expect(terminal.foregroundPgid()).toBeUndefined();
  });

  it('닫은 뒤, 메서드가 없는 가상 터미널, 읽다 던지면 모른다', async () => {
    const closing = await openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/work', spawnPty: () => pty({ foregroundPgid: () => 200 }).value });
    closing.close();
    expect(closing.foregroundPgid()).toBeUndefined();
    const without = await openHostTerminal({ id: 'main', size: { cols: 80, rows: 24 }, cwd: '/work', spawnPty: () => pty({}).value });
    expect(without.foregroundPgid()).toBeUndefined();
    const throwing = await openHostTerminal({
      id: 'main',
      size: { cols: 80, rows: 24 },
      cwd: '/work',
      spawnPty: () =>
        pty({
          foregroundPgid: () => {
            throw new Error('닫힌 fd');
          },
        }).value,
    });
    expect(throwing.foregroundPgid()).toBeUndefined();
  });
});
