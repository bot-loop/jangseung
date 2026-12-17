import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterAll, afterEach, describe, expect, it } from 'vitest';
import { parseBackendRules, rulesRefusal } from '../backend-rules';
import { chooseBackend, resetBackendRulesCache, type RoutingDeps } from './backend-rules';
import { StudioError } from './errors';

/**
 * 규칙으로 고르기(#822)의 Node·Rust 차등 벡터(`--engine rust`의 `route: rules`, #1806). 같은 파일(`crates/jangseung-guard/tests/vectors/backend-rules-vectors.json`)을
 * Rust 시험(`crates/jangseung-guard/tests/backend_rules_vectors.rs`)도 읽는다. 기대값은 이 시험이 진짜 Node 함수(`parseBackendRules`·`chooseBackend`)로 만든다(손으로 쓰지 않는다).
 *
 * - `parse`: 규칙 파일 글 → `JSON.parse` → `parseBackendRules(value, allowed)`. 결과 규칙은 `JSON.stringify`한 글, 형식 오류는 던진 글. 깨진 JSON은 V8의 글을 Rust가 같게 낼 수 없어 `jsonError`만 적는다.
 *   쓸 수 없는 글(깨진 JSON·형식 오류)이면 규칙으로 고르는 요청을 거절하는 글(`refusal`, `rulesRefusal`, #1866)도 적는다
 * - `choose`: 임시 규칙 파일(`null`이면 파일 없음)과 가짜 로그인 확인(`notReady`: `backend|accountId` → 까닭)으로 `chooseBackend`를 부른다.
 *   고른 결과(`routing`, `JSON.stringify`)나 409의 글, 그리고 로그인 확인을 부른 순서(`checked`)를 적는다
 * - `rustUnknown`: Rust가 JS와 같게 읽는다고 확신할 수 없어 "모름"으로 닫는 사례(ASCII 밖의 대소문자 글자를 키워드로 견줌). Node의 기대값은 그대로 적는다
 *
 * 벡터를 다시 만들 때(저장소 루트): `cd apps/studio && WRITE_BACKEND_RULES_VECTORS=1 pnpm exec vitest run lib/server/backend-rules-vectors.test.ts`. 보통은 파일과 같은지만 본다.
 * 임시 폴더만 쓴다. 기계에 달린 값(홈 경로 등)은 벡터에 넣지 않는다.
 */
const VECTORS = new URL('../../../../crates/jangseung-guard/tests/vectors/backend-rules-vectors.json', import.meta.url);
const WRITE = process.env.WRITE_BACKEND_RULES_VECTORS === '1';

interface ParseInput {
  op: 'parse';
  name: string;
  text: string;
  allowed: string[];
  rustUnknown?: boolean;
}
interface ChooseInput {
  op: 'choose';
  name: string;
  /** 규칙 파일의 글. null이면 파일이 없다 */
  text: string | null;
  allowed: string[];
  defaultBackend: string;
  request: string;
  intent: 'build' | 'ask';
  /** 터미널로 띄울 수 없는 까닭(`input.only`) */
  only?: Record<string, string>;
  /** 로그인 확인이 실패하는 후보(`backend|accountId`, 기본 계정은 `backend|`) → 까닭 */
  notReady?: Record<string, string>;
  rustUnknown?: boolean;
}
type Input = ParseInput | ChooseInput;

const ALL = ['claude-code', 'codex', 'commandcode', 'opencode', 'gemini', 'api'];
const MAIN = ['claude-code', 'codex'];
const rules = (value: unknown) => JSON.stringify(value);

const inputs: Input[] = [
  // ── 형식 검사 ──
  { op: 'parse', name: '빈 객체', text: '{}', allowed: MAIN },
  { op: 'parse', name: 'rules가 null이면 빈 목록', text: '{"rules":null}', allowed: MAIN },
  { op: 'parse', name: '객체가 아님(배열)', text: '[]', allowed: MAIN },
  { op: 'parse', name: '객체가 아님(null)', text: 'null', allowed: MAIN },
  { op: 'parse', name: '객체가 아님(글)', text: '"x"', allowed: MAIN },
  { op: 'parse', name: 'rules가 목록이 아님', text: '{"rules":{}}', allowed: MAIN },
  { op: 'parse', name: '규칙 51개', text: rules({ rules: Array.from({ length: 51 }, () => ({ backend: 'codex' })) }), allowed: MAIN },
  { op: 'parse', name: '규칙 50개', text: rules({ rules: Array.from({ length: 50 }, () => ({ backend: 'codex' })) }), allowed: MAIN },
  { op: 'parse', name: '규칙이 객체가 아님', text: '{"rules":[1]}', allowed: MAIN },
  { op: 'parse', name: '규칙이 null', text: '{"rules":[null]}', allowed: MAIN },
  { op: 'parse', name: 'when이 null', text: '{"rules":[{"when":null,"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'when이 배열', text: '{"rules":[{"when":[],"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'when 오류가 backend 오류보다 먼저', text: '{"rules":[{"when":5,"backend":"nope"}]}', allowed: MAIN },
  { op: 'parse', name: 'intent가 틀림', text: '{"rules":[{"when":{"intent":"Build"},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'intent가 null', text: '{"rules":[{"when":{"intent":null},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'complexity가 목록이 아님', text: '{"rules":[{"when":{"complexity":"simple"},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'complexity에 모르는 값', text: '{"rules":[{"when":{"complexity":["simple","hard"]},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'complexity는 정한 순서로 한 번씩', text: '{"rules":[{"when":{"complexity":["complex","simple","complex"]},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'complexity가 비면 조건 없음', text: '{"rules":[{"when":{"complexity":[]},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'risk가 틀림', text: '{"rules":[{"when":{"risk":"low"},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'keywords가 목록이 아님', text: '{"rules":[{"when":{"keywords":"db"},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'keywords 21개', text: rules({ rules: [{ when: { keywords: Array.from({ length: 21 }, (_, i) => `k${i}`) }, backend: 'codex' }] }), allowed: MAIN },
  { op: 'parse', name: 'keywords에 글이 아닌 값', text: '{"rules":[{"when":{"keywords":["db",3]},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'keywords의 빈 글은 빼고 앞뒤 공백을 걷는다', text: '{"rules":[{"when":{"keywords":["  db ","   ",""]},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: 'keywords가 모두 비면 조건 없음', text: '{"rules":[{"when":{"keywords":[" "]},"backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: '키워드 101자', text: rules({ rules: [{ when: { keywords: ['a'.repeat(101)] }, backend: 'codex' }] }), allowed: MAIN },
  { op: 'parse', name: '길이는 UTF-16 단위(이모지 50개 = 100)', text: rules({ rules: [{ backend: 'codex', model: '😀'.repeat(50) }] }), allowed: MAIN },
  { op: 'parse', name: '길이는 UTF-16 단위(이모지 51개 = 102)', text: rules({ rules: [{ backend: 'codex', model: '😀'.repeat(51) }] }), allowed: MAIN },
  { op: 'parse', name: '길이는 걷기 전 글로 잰다', text: rules({ rules: [{ backend: 'codex', model: ` ${'m'.repeat(99)} ` }] }), allowed: MAIN },
  { op: 'parse', name: 'backend가 없음', text: '{"rules":[{"when":{}}]}', allowed: MAIN },
  { op: 'parse', name: 'backend가 빈칸', text: '{"rules":[{"backend":"   "}]}', allowed: MAIN },
  { op: 'parse', name: 'backend가 글이 아님', text: '{"rules":[{"backend":7}]}', allowed: MAIN },
  { op: 'parse', name: 'backend는 앞뒤 공백을 걷어 견준다', text: '{"rules":[{"backend":" codex "}]}', allowed: MAIN },
  { op: 'parse', name: '허용하지 않는 backend', text: '{"rules":[{"backend":"gemini"}]}', allowed: MAIN },
  { op: 'parse', name: '대소문자가 다른 backend', text: '{"rules":[{"backend":"Codex"}]}', allowed: MAIN },
  { op: 'parse', name: '허용하지 않는 backend(정해 둔 이름이 아님)', text: '{"rules":[{"backend":"codex"},{"backend":"내 AI: 이 스튜디오가 허용하지 않는 백엔드입니다: codex"}]}', allowed: MAIN },
  { op: 'parse', name: '허용하지 않는 backend(demo)', text: '{"fallback":{"backend":"demo"}}', allowed: MAIN },
  { op: 'parse', name: 'model 빈칸은 없음', text: '{"rules":[{"backend":"codex","model":"  "}]}', allowed: MAIN },
  { op: 'parse', name: 'model이 글이 아님', text: '{"rules":[{"backend":"codex","model":null}]}', allowed: MAIN },
  { op: 'parse', name: 'BOM·폭 없는 공백은 JS trim이 걷는다', text: rules({ rules: [{ backend: 'codex', model: '﻿ o3  ' }] }), allowed: MAIN },
  { op: 'parse', name: 'U+0085는 JS trim이 걷지 않는다', text: rules({ rules: [{ backend: 'codex', model: '\u0085o3' }] }), allowed: MAIN },
  { op: 'parse', name: 'accountId 꼴', text: '{"rules":[{"backend":"codex","accountId":"work-2"}]}', allowed: MAIN },
  { op: 'parse', name: 'accountId 대문자', text: '{"rules":[{"backend":"codex","accountId":"Work"}]}', allowed: MAIN },
  { op: 'parse', name: 'accountId 하이픈으로 시작', text: '{"rules":[{"backend":"codex","accountId":"-work"}]}', allowed: MAIN },
  { op: 'parse', name: 'accountId 40자', text: rules({ rules: [{ backend: 'codex', accountId: 'a'.repeat(40) }] }), allowed: MAIN },
  { op: 'parse', name: 'accountId 41자', text: rules({ rules: [{ backend: 'codex', accountId: 'a'.repeat(41) }] }), allowed: MAIN },
  { op: 'parse', name: 'accountId 줄바꿈 끝(앞뒤 공백을 걷은 뒤 견줌)', text: rules({ rules: [{ backend: 'codex', accountId: 'work\n' }] }), allowed: MAIN },
  { op: 'parse', name: 'fallback이 null', text: '{"rules":[],"fallback":null}', allowed: MAIN },
  { op: 'parse', name: 'fallback이 배열', text: '{"rules":[],"fallback":[]}', allowed: MAIN },
  { op: 'parse', name: 'fallback이 글', text: '{"rules":[],"fallback":"codex"}', allowed: MAIN },
  { op: 'parse', name: 'fallback 허용 밖', text: '{"rules":[],"fallback":{"backend":"gemini"}}', allowed: MAIN },
  { op: 'parse', name: 'fallback 모델·계정', text: '{"fallback":{"backend":"claude-code","model":"opus","accountId":"home"}}', allowed: MAIN },
  { op: 'parse', name: '같은 키는 뒤의 값', text: '{"rules":[{"backend":"gemini","backend":"codex"}]}', allowed: MAIN },
  { op: 'parse', name: '__proto__ 키는 그냥 키', text: '{"__proto__":{"rules":5},"rules":[{"backend":"codex","__proto__":{"backend":"x"}}]}', allowed: MAIN },
  { op: 'parse', name: '모든 조건', text: '{"rules":[{"when":{"keywords":["a","B"],"risk":"normal","complexity":["normal"],"intent":"ask"},"model":"m","backend":"claude-code","accountId":"a1","extra":1}]}', allowed: MAIN },
  { op: 'parse', name: 'BOM으로 시작하면 JSON.parse가 거절', text: '﻿{"rules":[]}', allowed: MAIN },
  { op: 'parse', name: '깨진 JSON', text: '{"rules":[', allowed: MAIN },
  { op: 'parse', name: '빈 글', text: '', allowed: MAIN },
  { op: 'parse', name: 'JSON 앞뒤 공백', text: ' \n\t{"rules":[]}\r\n ', allowed: MAIN },
  { op: 'parse', name: '허용 목록이 비면 모두 거절', text: '{"rules":[{"backend":"codex"}]}', allowed: [] },

  // ── 고르기 ──
  { op: 'choose', name: '파일이 없으면 서버 기본', text: null, allowed: MAIN, defaultBackend: 'claude-code', request: 'hello.txt를 고쳐 주세요', intent: 'build' },
  {
    op: 'choose',
    name: '파일이 없고 서버 기본이 로그인 전이면 409',
    text: null,
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: 'hello.txt를 고쳐 주세요',
    intent: 'build',
    notReady: { 'claude-code|': '로컬 Claude Code를 쓸 수 없습니다: Claude Code에 로그인돼 있지 않습니다.' },
  },
  {
    op: 'choose',
    name: '키워드 규칙이 모델을 고른다(대소문자 무시)',
    text: rules({ rules: [{ when: { keywords: ['README'] }, backend: 'claude-code', model: 'opus' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: 'readme를 고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '맞지 않는 규칙은 건너뛰고 기본값',
    text: rules({ rules: [{ when: { keywords: ['db'] }, backend: 'codex' }], fallback: { backend: 'claude-code', model: 'sonnet' } }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: '화면을 고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '의도 조건',
    text: rules({ rules: [{ when: { intent: 'ask' }, backend: 'codex' }, { when: { intent: 'build' }, backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: '설명해 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '읽기만 의도',
    text: rules({ rules: [{ when: { intent: 'ask' }, backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: '설명해 주세요',
    intent: 'ask',
  },
  {
    op: 'choose',
    name: '모든 조건의 글',
    text: rules({ rules: [{ when: { intent: 'build', complexity: ['complex', 'simple', 'normal'], risk: 'normal', keywords: ['hello', 'x'] }, backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: 'hello.txt를 고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '위험 조건',
    text: rules({ rules: [{ when: { risk: 'high' }, backend: 'codex' }, { when: { risk: 'normal' }, backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: '운영 데이터베이스의 users 테이블을 drop하고 결제 마이그레이션을 실행해 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '복잡도 조건',
    text: rules({ rules: [{ when: { complexity: ['complex'] }, backend: 'codex' }, { when: { complexity: ['simple', 'normal'] }, backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: 'hello.txt를 고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '로그인 전 후보를 건너뛰고 다음',
    text: rules({ rules: [{ backend: 'codex' }], fallback: { backend: 'claude-code' } }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
    notReady: { 'codex|': '로컬 Codex를 쓸 수 없습니다: 로그인 전' },
  },
  {
    op: 'choose',
    name: '같은 CLI·같은 계정은 한 번만 확인한다',
    text: rules({ rules: [{ backend: 'codex' }, { backend: 'codex', model: 'o3' }, { backend: 'codex', accountId: 'work' }] }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
    notReady: { 'codex|': '로그인 전', 'codex|work': '계정이 목록에 없습니다: work' },
  },
  {
    op: 'choose',
    name: '모두 쓸 수 없으면 까닭을 모아 409(계정 표시)',
    text: rules({ rules: [{ backend: 'codex', accountId: 'work' }], fallback: { backend: 'claude-code', accountId: 'home' } }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
    notReady: { 'codex|work': '로그인 전 A', 'claude-code|home': '로그인 전 B' },
  },
  {
    op: 'choose',
    name: '계정을 고른 기본값은 그 계정으로 확인한다',
    text: rules({ fallback: { backend: 'claude-code', accountId: 'home' } }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: '고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '터미널로 띄울 수 없는 후보는 확인하지 않고 건너뛴다',
    text: rules({ rules: [{ backend: 'gemini' }, { backend: 'api' }] }),
    allowed: ALL,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
    only: { gemini: 'Gemini 세션 터미널은 실험 기능이라 JANGSEUNG_EXPERIMENTAL=1이 필요합니다', api: '컨테이너 방식 터미널은 API 모드(자체 CLI)를 띄우지 않습니다. Claude Code나 Codex를 고르세요' },
  },
  {
    op: 'choose',
    name: '서버 기본이 허용 목록에 없으면 건너뛰고 409',
    text: null,
    allowed: ['codex'],
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
  },
  { op: 'choose', name: '깨진 규칙 파일은 409(로그인 확인 전)', text: '{"rules":[', allowed: MAIN, defaultBackend: 'claude-code', request: '고쳐 주세요', intent: 'build' },
  {
    op: 'choose',
    name: '형식이 틀린 규칙 파일은 409',
    text: rules({ rules: [{ backend: 'codex' }, { when: { complexity: ['hard'] }, backend: 'codex' }] }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '모르는 이름의 백엔드를 가리키는 규칙 파일은 이름을 싣지 않고 409',
    text: rules({ rules: [{ backend: '/home/me/secret' }] }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '허용하지 않는 백엔드를 가리키는 규칙 파일은 409',
    text: rules({ rules: [{ backend: 'codex' }], fallback: { backend: 'gemini' } }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '기본값이 있으면 서버 기본을 붙이지 않는다',
    text: rules({ rules: [], fallback: { backend: 'codex' } }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: '고쳐 주세요',
    intent: 'build',
    notReady: { 'codex|': '로그인 전' },
  },
  {
    op: 'choose',
    name: '키워드는 요청 글의 부분 글자로 견준다',
    text: rules({ rules: [{ when: { keywords: ['x.t'] }, backend: 'codex' }, { when: { keywords: ['LLO'] }, backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: 'hello.txt를 고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: '한글 키워드',
    text: rules({ rules: [{ when: { keywords: ['고쳐'] }, backend: 'claude-code', model: 'haiku' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: 'hello.txt를 고쳐 주세요',
    intent: 'build',
  },
  {
    op: 'choose',
    name: 'ASCII 밖 대소문자 글자가 든 요청을 키워드로 견줌',
    text: rules({ rules: [{ when: { keywords: ['café'] }, backend: 'codex' }] }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: 'CAFÉ 화면을 고쳐 주세요',
    intent: 'build',
    rustUnknown: true,
  },
  {
    op: 'choose',
    name: 'ASCII 밖 대소문자 글자가 든 키워드',
    text: rules({ rules: [{ when: { keywords: ['Σ'] }, backend: 'codex' }] }),
    allowed: MAIN,
    defaultBackend: 'claude-code',
    request: 'hello',
    intent: 'build',
    rustUnknown: true,
  },
  {
    op: 'choose',
    name: '키워드가 없는 규칙은 ASCII 밖 대소문자 글자도 괜찮다',
    text: rules({ rules: [{ backend: 'claude-code' }] }),
    allowed: MAIN,
    defaultBackend: 'codex',
    request: 'CAFÉ 화면을 고쳐 주세요',
    intent: 'build',
  },
];

interface ParseExpect {
  rules: string | null;
  error: string | null;
  jsonError: boolean;
  /** 규칙으로 고르는 요청을 거절하는 글(쓸 수 없는 글일 때) */
  refusal: string | null;
}
interface ChooseExpect {
  status: 201 | 409;
  routing?: string;
  error?: string;
  checked: string[];
}
type Case = Input & { expect: ParseExpect | ChooseExpect };

const roots: string[] = [];
const savedFile = process.env.JANGSEUNG_BACKEND_RULES_FILE;
afterEach(() => {
  if (savedFile === undefined) delete process.env.JANGSEUNG_BACKEND_RULES_FILE;
  else process.env.JANGSEUNG_BACKEND_RULES_FILE = savedFile;
  resetBackendRulesCache();
});
afterAll(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function runParse(input: ParseInput): ParseExpect {
  let value: unknown;
  try {
    value = JSON.parse(input.text);
  } catch {
    return { rules: null, error: null, jsonError: true, refusal: rulesRefusal({ kind: 'json' }) };
  }
  try {
    return { rules: JSON.stringify(parseBackendRules(value, input.allowed)), error: null, jsonError: false, refusal: null };
  } catch (error) {
    const message = (error as Error).message;
    return { rules: null, error: message, jsonError: false, refusal: rulesRefusal({ kind: 'format', message }) };
  }
}

async function runChoose(input: ChooseInput): Promise<ChooseExpect> {
  const root = mkdtempSync(path.join(tmpdir(), 'jangseung-rules-vec-'));
  roots.push(root);
  const file = path.join(root, 'backend-rules.json');
  if (input.text !== null) writeFileSync(file, input.text);
  process.env.JANGSEUNG_BACKEND_RULES_FILE = file;
  resetBackendRulesCache();
  const checked: string[] = [];
  const deps: RoutingDeps = {
    allowed: () => input.allowed,
    defaultBackend: () => input.defaultBackend,
    async ready(backend, _cwd, accountId) {
      const key = `${backend}|${accountId ?? ''}`;
      checked.push(key);
      const reason = input.notReady?.[key];
      if (reason !== undefined) throw new StudioError(409, reason);
    },
  };
  try {
    const decision = await chooseBackend({ request: input.request, intent: input.intent, cwd: root, only: (backend) => input.only?.[backend] }, deps);
    return { status: 201, routing: JSON.stringify(decision), checked };
  } catch (error) {
    if (!(error instanceof StudioError) || error.status !== 409) throw error;
    return { status: 409, error: error.message, checked };
  }
}

async function compute(): Promise<Case[]> {
  const cases: Case[] = [];
  for (const input of inputs) cases.push({ ...input, expect: input.op === 'parse' ? runParse(input) : await runChoose(input) });
  return cases;
}

describe('규칙으로 고르기 차등 벡터(Rust와 같은 파일)', () => {
  it('이름이 겹치지 않고 사례가 넉넉하다', () => {
    const names = inputs.map((input) => input.name);
    expect(new Set(names).size).toBe(names.length);
    expect(inputs.filter((input) => input.op === 'parse').length).toBeGreaterThanOrEqual(50);
    expect(inputs.filter((input) => input.op === 'choose').length).toBeGreaterThanOrEqual(20);
  });

  it('벡터 파일의 기대값이 지금의 Node 함수가 내는 값과 같다', async () => {
    const cases = await compute();
    const text = `${JSON.stringify({ cases }, null, 1)}\n`;
    if (WRITE) writeFileSync(VECTORS, text);
    expect(readFileSync(VECTORS, 'utf8')).toBe(text);
  });
});
