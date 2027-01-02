import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { colorDepth, deskConfigDir, loadDeskConfig, loadDeskLayout, parsePrefix, saveDeskConfig, saveDeskLayout } from './config';

let dir: string;

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'desk-config-'));
});

afterEach(() => {
  rmSync(dir, { recursive: true, force: true });
});

describe('desk 설정 폴더(#874)', () => {
  it('XDG_CONFIG_HOME이 있으면 그 아래, 없으면 홈의 .config 아래 jangseung이다', () => {
    expect(deskConfigDir({ XDG_CONFIG_HOME: '/x/conf', HOME: '/home/me' })).toBe('/x/conf/jangseung');
    expect(deskConfigDir({ HOME: '/home/me' })).toBe('/home/me/.config/jangseung');
    // 상대 경로 XDG_CONFIG_HOME은 명세대로 무시한다
    expect(deskConfigDir({ XDG_CONFIG_HOME: 'rel', HOME: '/home/me' })).toBe('/home/me/.config/jangseung');
  });
});

describe('앞글쇠 이름', () => {
  it('C-a, Ctrl-a, ctrl+A를 Ctrl-a 글자로 읽는다', () => {
    expect(parsePrefix('C-a')).toEqual({ key: '\x01', label: 'Ctrl-a' });
    expect(parsePrefix('Ctrl-a')).toEqual({ key: '\x01', label: 'Ctrl-a' });
    expect(parsePrefix('ctrl+A')).toEqual({ key: '\x01', label: 'Ctrl-a' });
    expect(parsePrefix('C-b')).toEqual({ key: '\x02', label: 'Ctrl-b' });
  });

  it('터미널이 다른 키로 보내는 글쇠(Ctrl-c·h·i·j·m)와 모르는 꼴은 받지 않는다', () => {
    for (const bad of ['C-c', 'C-h', 'C-i', 'C-j', 'C-m', 'a', 'C-1', 'Alt-a', '']) expect(parsePrefix(bad)).toBeUndefined();
  });
});

describe('desk.json 설정', () => {
  it('파일이 없으면 기본값이고 알림도 없다', () => {
    expect(loadDeskConfig(dir)).toEqual({ config: {}, warnings: [] });
  });

  it('앞글쇠·알림·마우스·색을 읽는다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ prefix: 'C-a', notify: false, mouse: false, color: '256' }));
    expect(loadDeskConfig(dir)).toEqual({ config: { prefix: { key: '\x01', label: 'Ctrl-a' }, notify: false, mouse: false, color: '256' }, warnings: [] });
  });

  it('updateCheck를 읽고, 불리언이 아니면 알린다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ updateCheck: false }));
    expect(loadDeskConfig(dir)).toEqual({ config: { updateCheck: false }, warnings: [] });
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ updateCheck: 'no' }));
    const { config, warnings } = loadDeskConfig(dir);
    expect(config).toEqual({});
    expect(warnings.join('\n')).toMatch(/updateCheck/);
  });

  it('copyOnSelect를 읽고, 불리언이 아니면 알린다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ copyOnSelect: false }));
    expect(loadDeskConfig(dir)).toEqual({ config: { copyOnSelect: false }, warnings: [] });
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ copyOnSelect: 'yes' }));
    const { config, warnings } = loadDeskConfig(dir);
    expect(config).toEqual({});
    expect(warnings.join('\n')).toMatch(/copyOnSelect/);
  });

  it('prefixAscii를 읽고, 불리언이 아니면 끈 채로 알린다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ prefixAscii: true }));
    expect(loadDeskConfig(dir)).toEqual({ config: { prefixAscii: true }, warnings: [] });
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ prefixAscii: 'yes' }));
    const { config, warnings } = loadDeskConfig(dir);
    expect(config).toEqual({});
    expect(warnings.join('\n')).toMatch(/prefixAscii.*끔/);
  });

  it('잘못된 값은 기본값으로 두고 무엇이 틀렸는지 알린다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ prefix: 'C-c', notify: 'no', mouse: 1, color: 'rgb', extra: true }));
    const { config, warnings } = loadDeskConfig(dir);
    expect(config).toEqual({});
    expect(warnings.join('\n')).toMatch(/prefix/);
    expect(warnings.join('\n')).toMatch(/notify/);
    expect(warnings.join('\n')).toMatch(/mouse/);
    expect(warnings.join('\n')).toMatch(/color/);
  });

  it('JSON이 아니면 기본값으로 두고 알린다', () => {
    writeFileSync(join(dir, 'desk.json'), '{ prefix: ');
    const { config, warnings } = loadDeskConfig(dir);
    expect(config).toEqual({});
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toMatch(/desk\.json/);
  });
});

describe('배치 기억', () => {
  it('저장한 배치를 그대로 읽고, 폴더가 없으면 만든다', () => {
    const nested = join(dir, 'a', 'b-studio');
    saveDeskLayout(nested, { layout: 2, slots: ['s1', undefined, undefined, undefined], focus: 1, zoom: true, sidebarHidden: true });
    expect(JSON.parse(readFileSync(join(nested, 'desk-state.json'), 'utf8'))).toMatchObject({ layout: 2, slots: ['s1', null, null, null] });
    expect(loadDeskLayout(nested)).toEqual({ layout: 2, slots: ['s1', undefined, undefined, undefined], focus: 1, zoom: true, sidebarHidden: true });
  });

  it('없거나 깨진 파일, 이상한 값은 버린다', () => {
    expect(loadDeskLayout(dir)).toBeUndefined();
    writeFileSync(join(dir, 'desk-state.json'), 'nope');
    expect(loadDeskLayout(dir)).toBeUndefined();
    writeFileSync(join(dir, 'desk-state.json'), JSON.stringify({ layout: 3, slots: 'x', focus: 9 }));
    expect(loadDeskLayout(dir)).toEqual({ layout: 1, slots: [undefined, undefined, undefined, undefined], focus: 0, zoom: false, sidebarHidden: false });
  });

  it('저장하지 못하면 오류를 던진다(부르는 쪽이 알린다)', () => {
    const file = join(dir, 'file');
    writeFileSync(file, 'x');
    expect(() => saveDeskLayout(join(file, 'b-studio'), { layout: 1, slots: [undefined, undefined, undefined, undefined], focus: 0, zoom: false, sidebarHidden: false })).toThrow();
  });
});

describe('색 깊이', () => {
  it('COLORTERM이 truecolor·24bit면 24비트, 아니면 256색이다', () => {
    expect(colorDepth({ COLORTERM: 'truecolor' })).toBe('truecolor');
    expect(colorDepth({ COLORTERM: '24bit' })).toBe('truecolor');
    expect(colorDepth({ TERM_PROGRAM: 'Apple_Terminal' })).toBe('256');
    expect(colorDepth({})).toBe('256');
  });

  it('설정이 앞선다', () => {
    expect(colorDepth({ COLORTERM: 'truecolor' }, '256')).toBe('256');
    expect(colorDepth({ TERM_PROGRAM: 'Apple_Terminal' }, 'truecolor')).toBe('truecolor');
    expect(colorDepth({ COLORTERM: 'truecolor' }, 'auto')).toBe('truecolor');
  });
});

describe('색 팔레트(#887)', () => {
  it('theme은 dark·light를 받고, 그 밖은 알리고 기본값으로 둔다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ theme: 'light' }));
    expect(loadDeskConfig(dir)).toEqual({ config: { theme: 'light' }, warnings: [] });
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ theme: 'neon' }));
    const bad = loadDeskConfig(dir);
    expect(bad.config).toEqual({});
    expect(bad.warnings).toEqual([expect.stringContaining('theme')]);
  });
});

describe('카드 그림 설정(#902)', () => {
  it('sprites·animate·graphics를 읽고, 틀린 값은 기본값으로 두고 알린다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ sprites: 'named', animate: false, graphics: 'blocks' }));
    expect(loadDeskConfig(dir)).toEqual({ config: { sprites: 'named', animate: false, graphics: 'blocks' }, warnings: [] });
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ sprites: 'all', animate: 'yes', graphics: 'sixel' }));
    const { config, warnings } = loadDeskConfig(dir);
    expect(config).toEqual({});
    expect(warnings).toEqual([expect.stringContaining('animate'), expect.stringContaining('sprites'), expect.stringContaining('graphics')]);
  });
});

describe('설정 저장(#890)', () => {
  it('고친 값만 바꾸고 파일에 있던 다른 값은 그대로 둔다. 쓴 것은 다시 읽힌다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ notify: false, mine: { keep: true } }));
    saveDeskConfig(dir, { theme: 'light', prefix: { key: '\x01', label: 'Ctrl-a' } });
    const raw = JSON.parse(readFileSync(join(dir, 'desk.json'), 'utf8'));
    expect(raw).toEqual({ notify: false, mine: { keep: true }, theme: 'light', prefix: 'Ctrl-a' });
    expect(loadDeskConfig(dir).config).toEqual({ notify: false, theme: 'light', prefix: { key: '\x01', label: 'Ctrl-a' } });
  });

  it('파일이 없거나 JSON이 아니면 새로 쓴다(깨진 파일을 고칠 길)', () => {
    saveDeskConfig(join(dir, 'new'), { animate: false });
    expect(JSON.parse(readFileSync(join(dir, 'new', 'desk.json'), 'utf8'))).toEqual({ animate: false });
    writeFileSync(join(dir, 'desk.json'), '{ 깨짐');
    saveDeskConfig(dir, { mouse: false });
    expect(JSON.parse(readFileSync(join(dir, 'desk.json'), 'utf8'))).toEqual({ mouse: false });
  });

  it('깨진 설정은 새로 쓰기 전에 옆으로 옮겨 둔다(손으로 적은 값을 되찾을 수 있게)', () => {
    const file = join(dir, 'desk.json');
    for (const broken of ['{ "prefix": "C-a", "theme": "light",, }', '[1]']) {
      writeFileSync(file, broken);
      saveDeskConfig(dir, { mouse: false });
      expect(readFileSync(`${file}.broken`, 'utf8')).toBe(broken);
    }
    rmSync(`${file}.broken`);
    saveDeskConfig(dir, { mouse: true });
    expect(existsSync(`${file}.broken`)).toBe(false);
  });
});

describe('봐야 할 것 먼저(#922)', () => {
  it('완료 알림과 입력 필요 알림을 따로 끄는 값을 읽는다', () => {
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ notifyDone: false, notifyInput: true }));
    expect(loadDeskConfig(dir)).toEqual({ config: { notifyDone: false, notifyInput: true }, warnings: [] });
    writeFileSync(join(dir, 'desk.json'), JSON.stringify({ notifyDone: 'no' }));
    expect(loadDeskConfig(dir).warnings.join('\n')).toMatch(/notifyDone/);
  });

  it('안 본 세션(알림 표시, 끝남)을 배치와 함께 저장하고 읽는다', () => {
    saveDeskLayout(dir, { layout: 1, slots: [undefined, undefined, undefined, undefined], focus: 0, zoom: false, sidebarHidden: false, flagged: ['a'], unseenDone: ['b', 'c'] });
    expect(loadDeskLayout(dir)).toMatchObject({ flagged: ['a'], unseenDone: ['b', 'c'] });
    writeFileSync(join(dir, 'desk-state.json'), JSON.stringify({ layout: 1, flagged: 'x', unseenDone: [1, 'd'] }));
    expect(loadDeskLayout(dir)).toMatchObject({ unseenDone: ['d'] });
    expect(loadDeskLayout(dir)!.flagged).toBeUndefined();
  });
});

describe('desk 설정 파일의 자리 고르기(이름 바꾸기 7단계)', () => {
  it('파일마다 따로 고른다: 옛 폴더의 desk.json과 새 폴더의 desk-state.json을 함께 읽는다', () => {
    const home = dir;
    const next = join(home, '.config', 'jangseung');
    const legacy = join(home, '.config', 'b-studio');
    mkdirSync(next, { recursive: true });
    mkdirSync(legacy, { recursive: true });
    writeFileSync(join(legacy, 'desk.json'), JSON.stringify({ color: '256' }));
    writeFileSync(join(next, 'desk-state.json'), JSON.stringify({ layout: 2, slots: ['a', 'b'] }));
    expect(loadDeskConfig(next).config.color).toBe('256');
    expect(loadDeskLayout(next)?.layout).toBe(2);
  });

  it('저장은 고른 자리에 한다: 옛 자리에 파일이 있으면 거기에 쓰고 새 자리에 새로 만들지 않는다', () => {
    const next = join(dir, '.config', 'jangseung');
    const legacy = join(dir, '.config', 'b-studio');
    mkdirSync(legacy, { recursive: true });
    writeFileSync(join(legacy, 'desk.json'), JSON.stringify({ color: '256' }));
    saveDeskConfig(next, { notify: false });
    expect(JSON.parse(readFileSync(join(legacy, 'desk.json'), 'utf8'))).toEqual({ color: '256', notify: false });
    expect(existsSync(join(next, 'desk.json'))).toBe(false);
  });

  it('둘 다 없으면 새 자리에 만든다', () => {
    const next = join(dir, '.config', 'jangseung');
    saveDeskConfig(next, { notify: false });
    expect(JSON.parse(readFileSync(join(next, 'desk.json'), 'utf8'))).toEqual({ notify: false });
    expect(existsSync(join(dir, '.config', 'b-studio'))).toBe(false);
  });
});
