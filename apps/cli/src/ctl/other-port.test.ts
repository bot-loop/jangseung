import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, type RequestListener, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { createServer as createTcp } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { usedByOther } from './connect';
import { ctlMain } from './main';
import { EXIT } from './phase';

// 스튜디오가 꺼져 있고 그 포트를 다른 프로그램이 쓸 때. 임시 HOME과 운영체제가 준 빈 포트만 쓴다(3000에는 요청하지 않는다)
let home: string;
const servers: Array<{ close: (done: () => void) => unknown; closeAllConnections?: () => void }> = [];

beforeEach(() => {
  home = mkdtempSync(path.join(tmpdir(), 'other-port-'));
  mkdirSync(path.join(home, '.cache', 'jangseung', 'launch'), { recursive: true });
  writeFileSync(path.join(home, '.cache', 'jangseung', 'launch', 'local-token'), 'secret-token');
});
afterEach(async () => {
  for (const server of servers.splice(0)) {
    server.closeAllConnections?.();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
  rmSync(home, { recursive: true, force: true });
});

async function listen(server: Server | ReturnType<typeof createTcp>): Promise<number> {
  servers.push(server as never);
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return (server.address() as AddressInfo).port;
}
const http = (handler: RequestListener) => listen(createServer(handler));

/** launch가 남긴 기록의 포트로 ls를 부른다(포트를 적지 않는다) */
async function ls(port: number, ...options: string[]) {
  writeFileSync(path.join(home, '.cache', 'jangseung', 'launch', 'studio.pid'), JSON.stringify({ pid: 1, port, mode: 'local' }));
  const err: string[] = [];
  const code = await ctlMain(['ls', ...options], { env: { HOME: home }, out: () => {}, err: (line) => err.push(line) });
  return { code, text: err.join('\n') };
}

describe('스튜디오가 꺼져 있고 그 포트를 다른 프로그램이 쓸 때', () => {
  it('404, 아무 주소에나 답하는 화면, HTTP가 아닌 프로그램 모두 꺼져 있다고 말하고 켜는 법을 보인다', async () => {
    const ports = [
      await http((_request, response) => response.writeHead(404).end('nope')),
      await http((_request, response) => response.writeHead(200, { 'content-type': 'text/html' }).end('<html></html>')),
      await listen(createTcp((socket) => socket.on('error', () => {}).end('SSH-2.0-x\r\n', () => socket.destroy()))),
    ];
    for (const port of ports) {
      const result = await ls(port);
      expect(result.code).toBe(EXIT.unreachable);
      expect(result.text).toBe(`스튜디오가 꺼져 있습니다. 그 포트(${port})는 다른 프로그램이 쓰고 있습니다. 켭니다: jangseung`);
    }
  });

  it('누가 쓰는지 볼 때는 토큰을 싣지 않는다', async () => {
    const health: Array<string | undefined> = [];
    await ls(
      await http((request, response) => {
        if (request.url === '/api/health') health.push(request.headers.cookie);
        response.writeHead(404).end();
      }),
    );
    expect(health).toEqual([undefined]);
  });

  it('포트 없이 붙은 스튜디오(주소가 빈 글)는 실패해도 다른 프로그램으로 읽지 않는다', async () => {
    expect(await usedByOther('')).toBe(false);
  });

  it('아무도 듣지 않으면 꺼져 있다고 하고, 포트를 적었으면 그 주소를 보인다. 스튜디오가 거절한 것이면 그 까닭을 그대로 보인다', async () => {
    const port = await listen(createTcp());
    await new Promise<void>((resolve) => servers.pop()!.close(() => resolve()));
    expect(await ls(port)).toEqual({ code: EXIT.unreachable, text: '스튜디오가 꺼져 있습니다. 켭니다: jangseung' });
    const chosen = (await ls(port, '--port', String(port))).text;
    expect(chosen).toContain('닿지 못했습니다');
    expect(chosen).toContain(String(port));

    const studio = await http((request, response) => {
      if (request.url === '/api/health') response.end(JSON.stringify({ app: 'b-studio' }));
      else response.writeHead(403, { 'content-type': 'application/json' }).end(JSON.stringify({ error: '로컬 토큰이 있는 요청만 받습니다' }));
    });
    expect((await ls(studio)).text).toBe('로컬 토큰이 있는 요청만 받습니다');
  });
});
