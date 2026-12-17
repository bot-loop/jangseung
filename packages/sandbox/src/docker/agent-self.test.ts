import { mkdtemp, readFile, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  agentGatewayFiles,
  agentRunArgs,
  AGENT_FIRST_PROMPT_ENV,
  AGENT_GATEWAY_TARGET,
  removeAgentGatewayConfig,
  SELF_AGENT_PROXY_FILE,
  SELF_AGENT_RC_FILE,
  writeAgentGatewayConfig,
  type AgentGatewayAddress,
} from './agent-terminal';
import { AGENT_CODEX_IMAGE } from './agent-image';
import { AGENT_SELF_BUNDLE, AGENT_SELF_TERMINAL_COMMAND, agentSelfFiles, agentSelfProxyFile } from './agent-self';

/**
 * 컨테이너 방식 자체 CLI(API 모드)의 파일과 이미지 정의. 가장 중요한 것: 컨테이너에 넘기는 어떤 산출물에도 서버의 모델 키가 없다.
 * 이 시험은 이미지·컨테이너를 만들지 않는다(정적 검사와 파일 쓰기뿐)
 */
const KEY = 'sk-ant-api03-SERVER-SECRET-KEY-0123456789abcdef';
const TOKEN = `bsmp_${'ab'.repeat(32)}`;
const address: AgentGatewayAddress = { hookUrl: 'http://host.docker.internal:41001', hookToken: 'h'.repeat(48), telemetryToken: 'telemetry-token', mcpUrl: 'http://host.docker.internal:41002/mcp', mcpToken: 'm'.repeat(48) };
const profile = { id: 'claude-x', provider: 'anthropic', model: 'claude-test-model', label: 'X', capabilities: ['tools'], contextWindow: 200000, pricing: { inputPerMillion: 1, outputPerMillion: 2 }, baselineQuality: 0.9, baselineLatencyMs: 100 };
const proxy = { profile, url: 'http://host.docker.internal:4321/api/model-proxy', token: TOKEN };
const root = path.resolve(__dirname, '../../../..');

describe('자체 CLI 파일', () => {
  it('프록시 파일에는 모델 설정·주소·세션 토큰만 있고, 직접 연결 필드(baseUrl·apiKeyEnv)는 뺀다', () => {
    const content = agentSelfProxyFile({ ...proxy, profile: { ...profile, baseUrl: 'https://api.anthropic.com', apiKeyEnv: 'ANTHROPIC_API_KEY' } });
    const parsed = JSON.parse(content) as { profile: Record<string, unknown>; proxy: { url: string; token: string } };
    expect(parsed.proxy).toEqual({ url: proxy.url, token: TOKEN });
    expect(parsed.profile.model).toBe('claude-test-model');
    expect('baseUrl' in parsed.profile).toBe(false);
    expect('apiKeyEnv' in parsed.profile).toBe(false);
    expect(content).not.toMatch(/apiKey/i);
  });

  it('관문 폴더의 파일 이름은 정해 둔 목록에 있어 쓰기와 정리가 함께 다룬다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'b-studio-self-'));
    try {
      const written = await writeAgentGatewayConfig('studio-s-1', address, dir, agentSelfFiles(proxy));
      const names = (await readdir(written)).sort();
      expect(names).toContain(SELF_AGENT_PROXY_FILE);
      expect(names).toContain(SELF_AGENT_RC_FILE);
      await removeAgentGatewayConfig('studio-s-1', dir);
      // 세션이 멈추면 토큰이 든 파일까지 모두 지운다(폴더도)
      await expect(readdir(written)).rejects.toThrow();
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it('완료 조건: 컨테이너에 넘기는 모든 산출물(관문 폴더의 파일, docker run 인자, 환경, 터미널 명령, 이미지 정의)에 서버 키가 없다', async () => {
    const dir = await mkdtemp(path.join(tmpdir(), 'b-studio-self-'));
    try {
      // 서버 환경에 키를 심어 둔다(서버 프로세스는 키를 갖고, 컨테이너로 가는 것은 아무것도 읽지 않는다는 것을 본다)
      process.env.JANGSEUNG_MODEL_PROXY_API_KEY = KEY;
      process.env.ANTHROPIC_API_KEY = KEY;
      const written = await writeAgentGatewayConfig('studio-s-2', address, dir, agentSelfFiles(proxy));
      const outputs: string[] = [];
      for (const name of await readdir(written)) outputs.push(await readFile(path.join(written, name), 'utf8'));
      outputs.push(...Object.values(agentGatewayFiles(address)), ...Object.values(agentSelfFiles(proxy)));
      outputs.push(AGENT_SELF_TERMINAL_COMMAND);
      outputs.push(agentRunArgs({ name: 'n', sandboxId: 's', projectRoot: '/p', masks: [], homeVolume: 'v', gatewayDir: written, image: AGENT_CODEX_IMAGE }).join('\n'));
      outputs.push(await readFile(path.join(root, 'packages/sandbox/agent-image/Dockerfile'), 'utf8'));
      outputs.push(await readFile(path.join(root, 'packages/sandbox/agent-image/Dockerfile.dockerignore'), 'utf8'));
      outputs.push(await readFile(path.join(root, 'packages/sandbox/agent-image/build.sh'), 'utf8'));
      for (const text of outputs) {
        expect(text).not.toContain(KEY);
        expect(text).not.toMatch(/sk-ant-/);
      }
      // docker run 인자에는 환경 변수가 정해 둔 넷뿐이다(모델 키 자리가 없다)
      const args = agentRunArgs({ name: 'n', sandboxId: 's', projectRoot: '/p', masks: [], homeVolume: 'v', gatewayDir: written });
      const envs = args.flatMap((arg, i) => (args[i - 1] === '--env' ? [arg.split('=')[0]] : []));
      expect(envs.sort()).toEqual(['HOME', 'LANG', 'NPM_CONFIG_PREFIX', 'PATH']);
    } finally {
      delete process.env.JANGSEUNG_MODEL_PROXY_API_KEY;
      delete process.env.ANTHROPIC_API_KEY;
      await rm(dir, { recursive: true, force: true });
    }
  });

  it('터미널 명령: 첫 요청은 환경 변수로만 받고, 번들을 부르는 함수와 rcfile이 관문 폴더의 것이다', () => {
    expect(AGENT_SELF_TERMINAL_COMMAND).toContain(AGENT_FIRST_PROMPT_ENV);
    expect(AGENT_SELF_TERMINAL_COMMAND).toContain(AGENT_SELF_BUNDLE);
    expect(AGENT_SELF_TERMINAL_COMMAND).toContain(`--rcfile '${AGENT_GATEWAY_TARGET}/${SELF_AGENT_RC_FILE}'`);
    // 모델 키 환경 변수를 읽거나 넘기지 않는다
    expect(AGENT_SELF_TERMINAL_COMMAND).not.toMatch(/API_KEY|ANTHROPIC|export /);
    expect(agentSelfFiles(proxy)[SELF_AGENT_RC_FILE]).toContain(AGENT_SELF_BUNDLE);
  });
});

describe('에이전트 이미지 정의(자체 CLI)', () => {
  it('Dockerfile: 번들은 이미지의 root 소유·쓰기 불가 자리에 들어가고, 네이티브 모듈은 번들 옆에 두 곳으로 들어가며, 판은 고정한다', async () => {
    const text = await readFile(path.join(root, 'packages/sandbox/agent-image/Dockerfile'), 'utf8');
    expect(text).toContain('COPY packages/sandbox/agent-image/bundle/agent-tty.mjs /opt/b-studio/agent/dist/agent-tty.mjs');
    expect(text).toContain('COPY --from=native /jangseung_node.node /opt/b-studio/agent/native/jangseung_node.node');
    expect(text).toContain('COPY --from=native /jangseung_node.node /opt/b-studio/sandbox/native/jangseung_node.node');
    // COPY가 chown·chmod보다 앞서야 번들도 root 소유·쓰기 불가가 된다
    expect(text.indexOf('COPY packages/sandbox/agent-image/bundle/agent-tty.mjs')).toBeLessThan(text.indexOf('chown -R root:root /opt/b-studio'));
    expect(AGENT_SELF_BUNDLE).toBe('/opt/b-studio/agent/dist/agent-tty.mjs');
    // native 단계의 Rust 판은 rust-toolchain.toml과 같다(이름 접기가 std의 Unicode 표를 따른다)
    const channel = /channel = "([\d.]+)"/.exec(await readFile(path.join(root, 'rust-toolchain.toml'), 'utf8'))?.[1];
    expect(channel).toBeTruthy();
    expect(text).toContain(`FROM rust:${channel}-bookworm AS native`);
    expect(text).toContain('cargo build --release --locked -p jangseung-node');
    // 받아서 바로 실행하는 설치와 최신 판은 쓰지 않는다. 번들·네이티브 모듈은 이 저장소에서 만든 것이다
    const instructions = text.split('\n').filter((line) => line.trim() && !line.trim().startsWith('#')).join('\n');
    expect(instructions).not.toMatch(/curl|wget|\| *(ba)?sh|@latest|:latest/);
    // 마지막 USER는 node
    expect(instructions.split('\n').filter((line) => line.startsWith('USER ')).at(-1)).toBe('USER node');
  });

  it('빌드 컨텍스트는 허용 목록이다: Rust 소스와 만들어 둔 번들만 보낸다(.env·키 파일이 들어가지 않는다)', async () => {
    const lines = (await readFile(path.join(root, 'packages/sandbox/agent-image/Dockerfile.dockerignore'), 'utf8')).split('\n').filter((line) => line.trim() && !line.startsWith('#'));
    expect(lines[0]).toBe('*');
    expect(lines.filter((line) => line.startsWith('!')).sort()).toEqual(['!Cargo.lock', '!Cargo.toml', '!crates', '!packages/sandbox/agent-image/bundle/agent-tty.mjs', '!packages/sandbox/agent-image/bundle/package.json']);
  });

  it('번들 스크립트의 관리 폴더가 컨테이너의 관문 폴더와 같고, 이미지 이름의 판이 올랐다', async () => {
    const script = await readFile(path.join(root, 'scripts/build-agent-bundle.mjs'), 'utf8');
    expect(script).toContain(`export const MANAGED_DIR = '${AGENT_GATEWAY_TARGET}';`);
    expect(AGENT_CODEX_IMAGE).toBe('b-studio-agent-codex:2');
  });
});
