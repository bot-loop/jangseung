import { execFile } from "node:child_process";
import { writeFileSync } from "node:fs";
import { mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import type { Sandbox } from "@jangseung/sandbox";
import {
  afterAll,
  afterEach,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import type { StudioEvent } from "../studio-events";

/**
 * 턴 끝 게이트(세션 터미널의 Stop 훅)가 "연속 차단의 끝"과 "백그라운드 서브에이전트의 쓰기"에서 막는 쪽으로 동작하는지 고정한다(#1575, 추적 #1565).
 * 실제 sessions.ts·작업 복사본·체크포인트·게이트가 돌고, 가짜는 샌드박스(Docker)와 세션 터미널(컨테이너의 CLI)뿐이다(`sessions-terminal-stop-failure.test.ts`와 같은 방식).
 * CLI와 서브에이전트가 하는 일은 훅을 부르는 것과 작업 복사본의 파일을 고치는 것이므로 테스트가 그 둘을 직접 한다. 훅 입력의 `agent_id`가 있으면 서브에이전트가 부른 것이다.
 * 여기는 지금 동작을 고정하는 시험이다. 게이트 판정·시도 상한(3)·돌려보내는 글은 바꾸지 않는다.
 *
 * 흉내 내지 못한 것: 실제 CLI의 연속 차단 상한(CLI가 같은 턴에서 Stop 거절을 몇 번까지 받는지)과 실제 서브에이전트의 시간 흐름. 훅 호출의 순서와 파일 쓰기 시점만 시험이 정한다.
 */
const fake = vi.hoisted(() => ({
  root: "",
  execCalls: [] as string[][],
  failCommands: [] as string[],
  /** 켜면 샌드박스를 켜지 못한다(샌드박스·도커 쪽 문제) */
  startFails: false as boolean,
  starts: 0,
  /** 값이 있으면 `start`가 이 약속이 풀릴 때까지 끝나지 않는다(샌드박스를 켜는 중으로 붙잡아 둔다) */
  startHold: undefined as Promise<void> | undefined,
  /** holdWord가 든 명령은 hold가 풀릴 때까지 끝나지 않는다(검증을 도는 중으로 붙잡아 둔다) */
  holdWord: undefined as string | undefined,
  hold: undefined as Promise<void> | undefined,
  /** 세션 터미널(CLI)에 보낸 Esc의 기록 */
  interrupts: [] as string[],
  /** 서비스가 떠 있는 주소(시험마다 계약을 내놓는 작은 서버) */
  serviceUrl: "http://127.0.0.1:1",
}));

vi.mock("@jangseung/sandbox", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@jangseung/sandbox")>();
  const sandbox = {
    id: "studio-stoploops-fake",
    name: "fake",
    async start() {
      fake.starts += 1;
      if (fake.startHold) await fake.startHold;
      if (fake.startFails)
        throw new actual.SandboxError(
          "도커에 닿지 못했습니다",
          "Cannot connect to the Docker daemon",
          { platform: true },
        );
      return [];
    },
    async restart(service: string) {
      return { service, containerPort: 8080, url: fake.serviceUrl };
    },
    async sync() {
      return { elapsedMs: 0, checks: 1 };
    },
    async endpoint(service: string) {
      return { service, containerPort: 8080, url: fake.serviceUrl };
    },
    async state() {
      return "running";
    },
    async stats() {
      return [];
    },
    async *logs() {},
    async exec(_service: string, command: string[]) {
      if (
        command[0] === "sh" &&
        command[2]?.startsWith("rm -f /tmp/b-studio-test-report.json ")
      )
        return { exitCode: 0, stdout: "", stderr: "" };
      fake.execCalls.push(command);
      if (fake.holdWord && command.includes(fake.holdWord)) await fake.hold;
      if (fake.failCommands.some((word) => command.includes(word)))
        return { exitCode: 1, stdout: "", stderr: "FAILED: OrderTest" };
      return { exitCode: 0, stdout: "ok", stderr: "" };
    },
    async execToFile() {
      return { exitCode: 0, stdout: "", stderr: "" };
    },
    async execFromFile() {
      return { exitCode: 0, stdout: "", stderr: "" };
    },
    redact: (text: string) => text,
    findSecrets: () => [],
    async callExternal() {
      return { decision: "deny" as const, status: 404, body: "", masked: 0 };
    },
    async destroy() {},
  } as unknown as Sandbox;
  return {
    ...actual,
    providerFromEnv: () => ({
      name: "fake",
      isolation: undefined,
      create: async () => sandbox,
    }),
  };
});

vi.mock("./projects", () => ({
  findProject: async () =>
    (await import("@jangseung/spec")).loadProject(fake.root),
}));
vi.mock("@jangseung/agent", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@jangseung/agent")>()),
  preflightCodex: async () => ({ ok: true as const }),
}));
vi.mock("./session-terminal", () => ({
  disposeSessionTerminal: async () => {},
  interruptSessionTerminal: (sessionId: string) => {
    fake.interrupts.push(sessionId);
  },
  noteSessionTerminalCli: () => {},
  sessionTerminalMode: () => "container",
  warnSessionTerminal: () => {},
  terminalPause: () => undefined,
}));

import {
  createSession,
  getSnapshot,
  openTerminalRunId,
  sessionTerminalTarget,
  stopSession,
  subscribe,
  terminalGatewayHandlersForTest,
} from "./sessions";

const saved = {
  mode: process.env.JANGSEUNG_MODE,
  auth: process.env.JANGSEUNG_AUTH,
  sessions: process.env.JANGSEUNG_SESSIONS_DIR,
  experimental: process.env.JANGSEUNG_EXPERIMENTAL,
  usage: process.env.JANGSEUNG_USAGE_DIR,
};

const STUDIO_YAML = `version: 1
name: stoploops
services:
  api: { source: managed, template: spring-boot, path: api, port: 8080, preview: openapi, contract: { extract: /v3/api-docs } }
workflow:
  required: [plan, implement, run, contract_check, test, review, checkpoint]
  tests:
    - name: unit
      service: api
      command: [./gradlew, test]
`;

beforeEach(async () => {
  const root = await mkdtemp(
    path.join(tmpdir(), "b-studio-stoploops-session-"),
  );
  const project = path.join(root, "project");
  await mkdir(path.join(project, "api/src"), { recursive: true });
  await writeFile(path.join(project, "studio.yaml"), STUDIO_YAML);
  await writeFile(
    path.join(project, "compose.yaml"),
    "services:\n  api: { build: ./api }\n",
  );
  await writeFile(path.join(project, "api/src/Order.java"), "class Order {}\n");
  fake.root = project;
  fake.execCalls = [];
  fake.failCommands = [];
  fake.startFails = false;
  fake.starts = 0;
  fake.startHold = undefined;
  fake.holdWord = undefined;
  fake.hold = undefined;
  fake.interrupts = [];
  await serveContract();
  process.env.JANGSEUNG_MODE = "api";
  process.env.JANGSEUNG_AUTH = "none";
  process.env.JANGSEUNG_EXPERIMENTAL = "1";
  process.env.JANGSEUNG_SESSIONS_DIR = path.join(root, "sessions");
  process.env.JANGSEUNG_USAGE_DIR = path.join(root, "usage");
  Object.assign(process.env, {
    GIT_AUTHOR_NAME: "verify",
    GIT_AUTHOR_EMAIL: "verify@example.com",
    GIT_COMMITTER_NAME: "verify",
    GIT_COMMITTER_EMAIL: "verify@example.com",
    JANGSEUNG_GIT_AUTHOR_NAME: "verify",
    JANGSEUNG_GIT_AUTHOR_EMAIL: "verify@example.com",
  });
});

const servers: Server[] = [];
const contract = {
  openapi: "3.0.1",
  paths: {
    "/api/orders": {
      get: {
        responses: {
          "200": {
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/OrderResponse" },
              },
            },
          },
        },
      },
    },
  },
  components: {
    schemas: {
      OrderResponse: {
        type: "object",
        properties: { id: { type: "string" }, memo: { type: "string" } },
      },
    },
  },
};

/** 게이트가 계약을 뽑는 서비스 */
async function serveContract(): Promise<void> {
  const server = createServer((_request, response) => {
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(contract));
  });
  servers.push(server);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  fake.serviceUrl = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
}

const openSessions: string[] = [];
afterEach(async () => {
  for (const server of servers.splice(0))
    await new Promise<void>((resolve) => server.close(() => resolve()));
  // 붙잡아 둔 약속을 풀고 세션을 멈춘다(남은 비동기 일이 다음 시험에 새지 않게)
  for (const id of openSessions.splice(0))
    await stopSession(id).catch(() => {});
});

afterAll(() => {
  for (const [key, value] of [
    ["JANGSEUNG_MODE", saved.mode],
    ["JANGSEUNG_AUTH", saved.auth],
    ["JANGSEUNG_SESSIONS_DIR", saved.sessions],
    ["JANGSEUNG_EXPERIMENTAL", saved.experimental],
    ["JANGSEUNG_USAGE_DIR", saved.usage],
  ] as const) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
});

interface Opened {
  id: string;
  work: string;
  gateway: ReturnType<typeof terminalGatewayHandlersForTest>;
  events: StudioEvent[];
  ofType<T extends StudioEvent["type"]>(
    type: T,
  ): Array<Extract<StudioEvent, { type: T }>>;
}

async function open({
  lazy = false,
}: { lazy?: boolean } = {}): Promise<Opened> {
  const id = (
    await createSession(
      "stoploops",
      "kim",
      "copy",
      lazy ? { boot: "on-demand" as const } : {},
    )
  ).id;
  openSessions.push(id);
  const started = Date.now();
  while (getSnapshot(id)?.status !== (lazy ? "idle" : "ready")) {
    if (Date.now() - started > 10_000)
      throw new Error(
        `세션이 준비되지 않았습니다 (${getSnapshot(id)?.status})`,
      );
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  const events: StudioEvent[] = [];
  subscribe(id, (event) => events.push(event));
  const { root } = sessionTerminalTarget(id);
  return {
    id,
    work: root,
    gateway: terminalGatewayHandlersForTest(id),
    events,
    ofType: (type) =>
      events.filter(
        (event): event is Extract<StudioEvent, { type: typeof type }> =>
          event.type === type,
      ),
  };
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(what: string, ready: () => boolean): Promise<void> {
  const started = Date.now();
  while (!ready()) {
    if (Date.now() - started > 10_000)
      throw new Error(`${what}이(가) 오지 않았습니다`);
    await sleep(10);
  }
}

async function finishedRuns(
  session: Opened,
  count: number,
): Promise<Array<Extract<StudioEvent, { type: "run_finished" }>>> {
  await until(
    `실행 닫힘 ${count}개`,
    () => session.ofType("run_finished").length >= count,
  );
  return session.ofType("run_finished");
}

const ORIGINAL = "class Order {}\n";
const fileOf = (session: Opened, file = "api/src/Order.java") =>
  readFile(path.join(session.work, file), "utf8");
const edit = (session: Opened, file: string, content: string) =>
  writeFile(path.join(session.work, file), content);
const git = async (session: Opened, ...args: string[]) =>
  (await promisify(execFile)("git", ["-C", session.work, ...args])).stdout;
const MEMO = "class Order { String memo; }\n";

/** CLI가 하는 대로: 쓰기 직전의 훅을 부르고(거절되지 않았으면) 파일을 고친다. agent는 서브에이전트의 id(훅 입력의 agent_id) */
async function write(
  session: Opened,
  file: string,
  content: string,
  agent?: string,
): Promise<Awaited<ReturnType<Opened["gateway"]["preTool"]>>> {
  const answer = await session.gateway.preTool({
    tool_name: "Write",
    tool_input: { file_path: `/workspace/${file}`, content },
    ...(agent ? { agent_id: agent } : {}),
  });
  if (!answer.deny) await edit(session, file, content);
  return answer;
}

/** 서버가 정한 시도 상한(`TERMINAL_MAX_VERIFY_ATTEMPTS`). 값을 바꾸면 이 시험이 알려 준다 */
const MAX_ATTEMPTS = 3;
/** 지켜보기 전용 훅(SubagentStop 등)을 부른다 */
function activity(
  session: Opened,
  input: Record<string, unknown>,
): Promise<void> {
  const handler = session.gateway.activity;
  if (!handler) throw new Error("관문에 activity 처리가 없습니다");
  return handler(input as never);
}
const GATE_FEEDBACK = "[jangseung 검증 게이트]";
const checkpointCount = (session: Opened) =>
  getSnapshot(session.id)!.checkpoints.length;
const gateRuns = () =>
  fake.execCalls.filter((command) => command.includes("test")).length;

/** 요청 하나를 열고 파일을 고친 뒤, 선언한 테스트가 실패하게 해 둔다 */
async function openFailingRun(session: Opened, content = MEMO): Promise<void> {
  await session.gateway.prompt({ prompt: "주문에 메모 필드 추가" });
  await write(session, "api/src/Order.java", content);
  fake.failCommands = ["test"];
}

/** 게이트가 상한까지 돌려보내다 닫는 것까지 간다. CLI는 두 번째부터 stop_hook_active: true로 부른다 */
async function stopUntilExhausted(
  session: Opened,
): Promise<{ answers: Array<{ feedback?: string; message?: string }> }> {
  const answers: Array<{ feedback?: string; message?: string }> = [];
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt++)
    answers.push(
      await session.gateway.stop({
        stop_hook_active: attempt > 1,
        last_assistant_message: `시도 ${attempt}`,
      }),
    );
  return { answers };
}

describe("1a. 시도 상한에 닿아 닫힌 뒤 같은 턴의 Stop이 또 온다", () => {
  it("stop_hook_active 값과 무관하게 게이트는 돌고, 상한에서 돌려보내지 않고 실패로 닫으며 사유가 이벤트에 남는다", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    // 첫 Stop도 stop_hook_active: true로 와도 건너뛰지 않는다(CLI의 값은 게이트가 믿지 않는다)
    const first = await session.gateway.stop({
      stop_hook_active: true,
      last_assistant_message: "추가했습니다.",
    });
    expect(first.feedback).toContain(GATE_FEEDBACK);
    const afterFirst = gateRuns();
    expect(afterFirst).toBeGreaterThan(0);
    const second = await session.gateway.stop({ stop_hook_active: true });
    expect(second.feedback).toContain(GATE_FEEDBACK);
    const afterSecond = gateRuns();
    expect(afterSecond).toBeGreaterThan(afterFirst);
    // 상한: 세 번째는 돌려보내지 않는다(돌려보내면 CLI가 끝나지 않는다). 실패로 닫고 되돌린다
    const last = await session.gateway.stop({
      stop_hook_active: true,
      last_assistant_message: "더는 못 고치겠습니다.",
    });
    expect(last.feedback).toBeUndefined();
    expect(last.message).toContain("검증 게이트를 3번 통과하지 못했습니다");
    // 세 번째도 게이트는 돌았다(상한은 돌려보내는 것만 멈춘다)
    expect(gateRuns()).toBeGreaterThan(afterSecond);

    const [finished] = await finishedRuns(session, 1);
    expect(finished).toMatchObject({ status: "failed" });
    expect(finished!.summary).toContain(
      "검증 게이트를 3번 통과하지 못했습니다",
    );
    // 사유는 횟수와 되돌림 안내다(마지막 실패 출력은 이 글에 싣지 않는다 — 돌려보낸 피드백에만 있었다)
    expect(finished!.summary).toContain("바뀐 파일 1개를 되돌렸습니다");
    expect(session.ofType("reverted")).toHaveLength(1);
    expect(checkpointCount(session)).toBe(before);
    expect(openTerminalRunId(session.id)).toBeUndefined();
    expect(await fileOf(session)).toBe(ORIGINAL);
  }, 30_000);

  it("닫힌 뒤 오는 Stop은 빈 답이다: 게이트를 다시 돌리지 않고, 체크포인트·되살아남·되돌림·이벤트가 없다(검사가 통과하게 바뀌어도)", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    const { answers } = await stopUntilExhausted(session);
    expect(answers.map((answer) => answer.feedback !== undefined)).toEqual([
      true,
      true,
      false,
    ]);
    const [finished] = await finishedRuns(session, 1);
    const runs = gateRuns();
    const eventCount = session.events.length;

    // 검사는 이제 통과한다. 그래도 닫힌 실행은 되살아나지 않는다
    fake.failCommands = [];
    for (const active of [true, true, false]) {
      const answer = await session.gateway.stop({
        stop_hook_active: active,
        last_assistant_message: "끝났습니다.",
      });
      // CLI를 다시 돌려보내는 답(feedback)이 없고, 알릴 글(message)도 없다
      expect(answer).toEqual({});
    }
    await sleep(50);
    expect(gateRuns()).toBe(runs);
    expect(checkpointCount(session)).toBe(before);
    expect(openTerminalRunId(session.id)).toBeUndefined();
    expect(getSnapshot(session.id)!.running).toBe(false);
    expect(session.ofType("run_finished")).toEqual([finished]);
    expect(session.ofType("reverted")).toHaveLength(1);
    expect(session.ofType("run_started")).toHaveLength(1);
    // 마지막 답의 기록(noteTurnEnded) 밖에 실행·체크포인트 이벤트가 새로 생기지 않았다
    expect(
      session.events
        .slice(eventCount)
        .filter((event) =>
          [
            "run_started",
            "run_finished",
            "reverted",
            "checkpoint",
            "failed",
            "done",
          ].includes(event.type),
        ),
    ).toEqual([]);
    expect(await git(session, "log", "--oneline", "-S", "memo")).toBe("");
  }, 30_000);

  it("닫힌 뒤 훅 없이 작업 복사본이 바뀌면(백그라운드 쓰기) Stop은 닫힌 실행을 되살리지 않고 새 실행을 열어 게이트에 넣는다(#1804)", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    await stopUntilExhausted(session);
    const [first] = await finishedRuns(session, 1);
    fake.failCommands = [];
    // 쓰기 직전의 훅이 오지 않는 쓰기(셸 명령 등)가 닫힌 실행 뒤에 일어났다
    await edit(session, "api/src/Order.java", "class Order { int late; }\n");
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).message,
    ).toContain("검증 통과 — 체크포인트");
    expect(checkpointCount(session)).toBe(before + 1);
    // 닫힌 실행은 실패 그대로이고, 새 실행이 따로 열려 닫혔다
    const runs = session.ofType("run_finished");
    expect(runs).toHaveLength(2);
    expect(runs[0]).toEqual(first);
    expect(await git(session, "status", "--porcelain")).not.toContain(
      "api/src/Order.java",
    );
  }, 30_000);

  it("닫힌 뒤 CLI가 쓰기 도구를 다시 부르면 새 실행이 열리고 시도 횟수는 처음부터다(닫힌 실행의 횟수를 물려받지 않는다)", async () => {
    const session = await open();
    await openFailingRun(session);
    await stopUntilExhausted(session);
    const [first] = await finishedRuns(session, 1);

    expect(await write(session, "api/src/Order.java", MEMO)).toEqual({});
    const reopened = openTerminalRunId(session.id);
    expect(reopened).toBeDefined();
    expect(reopened).not.toBe(first!.runId);
    // 새 실행의 첫 두 번은 돌려보낸다(상한 3은 실행마다 센다)
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).feedback,
    ).toContain(GATE_FEEDBACK);
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).feedback,
    ).toContain(GATE_FEEDBACK);
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).message,
    ).toContain("검증 게이트를 3번 통과하지 못했습니다");
    expect(session.ofType("run_finished")).toHaveLength(2);
  }, 30_000);
});

describe("1b. 게이트가 돌려보낸 뒤 CLI가 고치지 않고 턴을 끝낸다(다음 Stop이 오지 않는다)", () => {
  it("사람이 새 요청을 보내면 같은 실행에 이어 붙는다: 돌려보낸 변경은 검증 없이 체크포인트가 되지 않고, 횟수는 이어서 센다", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    const first = await session.gateway.stop({
      last_assistant_message: "추가했습니다.",
    });
    expect(first.feedback).toContain(GATE_FEEDBACK);
    const runId = openTerminalRunId(session.id);

    // CLI가 피드백을 받고도 고치지 않고 멈췄고, 사람이 새 요청을 보낸다
    await session.gateway.prompt({ prompt: "다른 걸 해 줘" });
    expect(openTerminalRunId(session.id)).toBe(runId);
    expect(session.ofType("run_started")).toHaveLength(1);
    expect(checkpointCount(session)).toBe(before);
    expect(await git(session, "log", "--oneline", "-S", "memo")).toBe("");

    // 새 요청의 턴 끝은 앞 변경까지 포함해 검증한다. 실패하면 돌려보내고, 두 번 더 실패하면 닫는다(횟수는 첫 Stop부터 이어서 센다)
    expect(
      (await session.gateway.stop({ stop_hook_active: false })).feedback,
    ).toContain(GATE_FEEDBACK);
    expect(checkpointCount(session)).toBe(before);
    const last = await session.gateway.stop({ stop_hook_active: true });
    expect(last.message).toContain("검증 게이트를 3번 통과하지 못했습니다");
    expect(checkpointCount(session)).toBe(before);
    expect(await fileOf(session)).toBe(ORIGINAL);
  }, 30_000);

  it("새 요청 뒤 검사가 통과하면 앞 변경도 게이트를 지난 내용으로 한 체크포인트가 된다(지난 검증 없이 먼저 나가지 않는다)", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    expect((await session.gateway.stop({})).feedback).toBeDefined();
    await session.gateway.prompt({ prompt: "다른 걸 해 줘" });
    expect(checkpointCount(session)).toBe(before);
    const runsBefore = gateRuns();
    fake.failCommands = [];
    expect((await session.gateway.stop({})).message).toContain(
      "검증 통과 — 체크포인트",
    );
    // 통과 판정은 새로 돈 게이트의 것이다
    expect(gateRuns()).toBeGreaterThan(runsBefore);
    expect(checkpointCount(session)).toBe(before + 1);
    expect(await git(session, "show", "HEAD:api/src/Order.java")).toBe(MEMO);
  }, 30_000);

  it("StopFailure로 끝나면 닫고 되돌린다. 다음 요청은 깨끗한 새 실행이고 피드백도 횟수도 물려받지 않는다", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    expect((await session.gateway.stop({})).feedback).toBeDefined();
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).feedback,
    ).toBeDefined();
    const closed = openTerminalRunId(session.id)!;

    await session.gateway.stopFailure({
      hook_event_name: "StopFailure",
      error: "rate_limit",
    });
    const [finished] = await finishedRuns(session, 1);
    expect(finished).toMatchObject({ status: "failed", runId: closed });
    expect(checkpointCount(session)).toBe(before);
    expect(await fileOf(session)).toBe(ORIGINAL);
    expect(openTerminalRunId(session.id)).toBeUndefined();

    // 새 요청: 새 실행. 검사가 통과하면 한 번에 통과한다
    fake.failCommands = [];
    const next = await session.gateway.prompt({ prompt: "다시 해 줘" });
    expect(next.note).toContain("되돌렸습니다");
    expect(openTerminalRunId(session.id)).not.toBe(closed);
    await write(
      session,
      "api/src/Order.java",
      "class Order { String again; }\n",
    );
    expect((await session.gateway.stop({})).message).toContain(
      "검증 통과 — 체크포인트",
    );
    expect(checkpointCount(session)).toBe(before + 1);
    expect(await git(session, "show", "HEAD:api/src/Order.java")).toContain(
      "again",
    );
    expect(await git(session, "log", "--oneline", "-S", "memo")).toBe("");

    // 앞 실행의 횟수(2번)를 물려받지 않았음을 실패로도 확인한다: 새 실행은 세 번째에야 닫힌다
    fake.failCommands = ["test"];
    await write(
      session,
      "api/src/Order.java",
      "class Order { String third; }\n",
    );
    await session.gateway.prompt({ prompt: "셋째" });
    expect((await session.gateway.stop({})).feedback).toBeDefined();
    expect((await session.gateway.stop({})).feedback).toBeDefined();
    expect((await session.gateway.stop({})).message).toContain(
      "3번 통과하지 못했습니다",
    );
  }, 60_000);
});

describe("2a. 주 에이전트의 Stop을 게이트가 검증하는 사이 서브에이전트가 쓴다", () => {
  it("검증이 도는 동안(테스트 실행 중) 서브에이전트가 쓰면 통과로 인정하지 않고, 쓴 내용은 체크포인트에 실리지 않는다. 다음 턴 끝에서 검증한 뒤 실린다", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await session.gateway.prompt({ prompt: "주문에 메모 필드 추가" });
    await write(session, "api/src/Order.java", MEMO);
    let release = (): void => {};
    fake.holdWord = "test";
    fake.hold = new Promise<void>((resolve) => (release = resolve));
    const stopping = session.gateway.stop({
      last_assistant_message: "추가했습니다.",
    });
    await until("검사 시작", () =>
      fake.execCalls.some((command) => command.includes("test")),
    );
    // 백그라운드 서브에이전트가 같은 작업 복사본에 쓴다(쓰기 직전 훅은 agent_id를 달고 온다)
    expect(
      await write(session, "api/src/Sub.java", "class Sub {}\n", "sub-1"),
    ).toEqual({});
    await edit(
      session,
      "api/src/Order.java",
      "class Order { String memo; /* 서브에이전트 */ }\n",
    );
    fake.holdWord = undefined;
    release();

    const answer = await stopping;
    expect(answer.feedback).toContain(
      "검증하는 동안 바뀐 파일이 있어 통과로 인정하지 않았습니다",
    );
    expect(answer.feedback).toContain("api/src/Sub.java");
    expect(answer.feedback).toContain("api/src/Order.java");
    expect(checkpointCount(session)).toBe(before);
    expect(await git(session, "log", "--oneline", "-S", "서브에이전트")).toBe(
      "",
    );
    expect(await git(session, "diff", "--cached", "--name-only")).toBe("");
    expect(getSnapshot(session.id)!.running).toBe(true);

    expect(
      (
        await session.gateway.stop({
          stop_hook_active: true,
          last_assistant_message: "서브에이전트까지 끝났습니다.",
        })
      ).message,
    ).toContain("검증 통과 — 체크포인트");
    expect(checkpointCount(session)).toBe(before + 1);
    expect(await git(session, "show", "HEAD:api/src/Sub.java")).toBe(
      "class Sub {}\n",
    );
  }, 30_000);

  it("게이트가 통과시킨 뒤 체크포인트를 저장하기 전에 서브에이전트가 쓰면(새 파일·내용 바꿈) 체크포인트에 실리지 않고 작업 복사본에만 남는다", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await session.gateway.prompt({ prompt: "주문에 메모 필드 추가" });
    await write(session, "api/src/Order.java", MEMO);
    let swapped = false;
    subscribe(session.id, (event) => {
      if (
        swapped ||
        event.type !== "agent" ||
        event.event.type !== "stage" ||
        event.event.stage !== "checkpoint"
      )
        return;
      swapped = true;
      writeFileSync(
        path.join(session.work, "api/src/Sub.java"),
        "class Sub {}\n",
      );
      writeFileSync(
        path.join(session.work, "api/src/Order.java"),
        "class Order { String memo; /* 검증하지 않은 줄 */ }\n",
      );
    });
    const answer = await session.gateway.stop({
      last_assistant_message: "추가했습니다.",
    });
    expect(swapped).toBe(true);
    expect(answer.feedback).toContain(
      "검증하는 동안 바뀐 파일이 있어 통과로 인정하지 않았습니다",
    );
    expect(checkpointCount(session)).toBe(before);
    expect(
      await git(session, "log", "--oneline", "-S", "검증하지 않은 줄"),
    ).toBe("");
    await expect(
      git(session, "cat-file", "-e", "HEAD:api/src/Sub.java"),
    ).rejects.toThrow();
    expect(await git(session, "diff", "--cached", "--name-only")).toBe("");
    expect(session.ofType("run_finished")).toEqual([]);
    // 쓴 내용은 지워지지 않고 작업 복사본에 남는다(다음 턴 끝이 검증한다)
    expect(await fileOf(session, "api/src/Sub.java")).toBe("class Sub {}\n");
  }, 30_000);
});

describe("2b. 통과·체크포인트 뒤에 서브에이전트가 파일을 쓴다", () => {
  async function passedCheckpoint(session: Opened): Promise<void> {
    await session.gateway.prompt({ prompt: "주문에 메모 필드 추가" });
    await write(session, "api/src/Order.java", MEMO);
    expect(
      (await session.gateway.stop({ last_assistant_message: "추가했습니다." }))
        .message,
    ).toContain("검증 통과 — 체크포인트");
  }

  it("쓰기 직전 훅을 거친 쓰기는 새 실행을 열고, 다음 Stop의 게이트가 검증하기 전까지 체크포인트가 되지 않는다. 게이트가 막으면 계속 막힌다", async () => {
    const session = await open();
    await passedCheckpoint(session);
    const after = checkpointCount(session);
    const first = openTerminalRunId(session.id);
    expect(first).toBeUndefined();

    expect(
      await write(session, "api/src/Sub.java", "class Sub {}\n", "sub-1"),
    ).toEqual({});
    const reopened = openTerminalRunId(session.id);
    expect(reopened).toBeDefined();
    expect(checkpointCount(session)).toBe(after);
    fake.failCommands = ["test"];
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).feedback,
    ).toContain(GATE_FEEDBACK);
    expect(checkpointCount(session)).toBe(after);
    await expect(
      git(session, "cat-file", "-e", "HEAD:api/src/Sub.java"),
    ).rejects.toThrow();
    fake.failCommands = [];
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).message,
    ).toContain("검증 통과 — 체크포인트");
    expect(checkpointCount(session)).toBe(after + 1);
    expect(await git(session, "show", "HEAD:api/src/Sub.java")).toBe(
      "class Sub {}\n",
    );
  }, 30_000);

  it("쓰기 직전 훅 없이 쓴 파일(셸 명령 등)은 그 뒤의 Stop이 새 실행을 열어 게이트에 넣는다(#1804): 막으면 피드백이고 체크포인트가 되지 않는다", async () => {
    const session = await open();
    await passedCheckpoint(session);
    const after = checkpointCount(session);

    await edit(session, "api/src/Sub.java", "class Sub {}\n");
    fake.failCommands = ["test"];
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).feedback,
    ).toContain(GATE_FEEDBACK);
    expect(checkpointCount(session)).toBe(after);
    await expect(
      git(session, "cat-file", "-e", "HEAD:api/src/Sub.java"),
    ).rejects.toThrow();
    fake.failCommands = [];
    expect((await session.gateway.stop({})).message).toContain(
      "검증 통과 — 체크포인트",
    );
    expect(await git(session, "show", "HEAD:api/src/Sub.java")).toBe(
      "class Sub {}\n",
    );
  }, 30_000);
});

describe("2c. SubagentStop 훅(지켜보기 전용 activity 통로)은 주 실행의 게이트·시도 횟수에 닿지 않는다", () => {
  const subagentStop = (agent = "sub-1") => ({
    hook_event_name: "SubagentStop",
    agent_id: agent,
    agent_type: "general-purpose",
    last_assistant_message: "서브에이전트가 끝났습니다.",
  });

  it("열린 실행에서 몇 번을 보내도(상한보다 많이) 실행을 닫지도 통과시키지도 않고 횟수를 세거나 되돌리지도 않는다", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await openFailingRun(session);
    expect((await session.gateway.stop({})).feedback).toBeDefined();
    const runId = openTerminalRunId(session.id);
    const runs = gateRuns();

    for (let index = 0; index < MAX_ATTEMPTS + 2; index++) {
      await activity(session, subagentStop(`sub-${index}`));
      await activity(session, { hook_event_name: "SubagentStop" });
    }
    expect(openTerminalRunId(session.id)).toBe(runId);
    expect(gateRuns()).toBe(runs);
    expect(checkpointCount(session)).toBe(before);
    expect(session.ofType("run_finished")).toEqual([]);
    expect(await fileOf(session)).toBe(MEMO);

    // 횟수는 Stop만 센다: 이미 한 번 돌려보냈으니 두 번째는 돌려보내고 세 번째에 닫힌다
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).feedback,
    ).toContain(GATE_FEEDBACK);
    await activity(session, subagentStop());
    expect(
      (await session.gateway.stop({ stop_hook_active: true })).message,
    ).toContain("검증 게이트를 3번 통과하지 못했습니다");
    expect(checkpointCount(session)).toBe(before);
  }, 30_000);

  it("열린 실행이 없을 때 보내도 실행을 열지 않고 체크포인트를 만들지 않는다(작업 복사본의 쓰기가 있어도)", async () => {
    const session = await open();
    const before = checkpointCount(session);
    await edit(session, "api/src/Sub.java", "class Sub {}\n");
    await activity(session, subagentStop());
    await sleep(50);
    expect(openTerminalRunId(session.id)).toBeUndefined();
    expect(session.ofType("run_started")).toEqual([]);
    expect(checkpointCount(session)).toBe(before);
    expect(getSnapshot(session.id)!.running).toBe(false);
  }, 30_000);
});
