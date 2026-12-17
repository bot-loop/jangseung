// jangseung이 만든 파일입니다. 고쳐도 다음에 터미널을 열 때 다시 쓰입니다.
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import http from 'node:http';
import { writeSync } from 'node:fs';

const TIMEOUT_SECONDS = {"session-start":15,"prompt":60,"pre-tool":1800,"read-guard":10,"stop":3600,"session-end":10,"stop-failure":120,"notification":15,"activity":5,"statusline":3,"ping":8};
const event = process.argv[2] ?? '';

function finish(output) {
  if (output !== undefined) writeAll(Buffer.from(JSON.stringify(output)));
  process.exit(0);
}

// process.stdout은 macOS의 파이프에서 비동기라, 쓰고 바로 끝내면 파이프 버퍼(64KB)를 넘는 몫이 버려진다. 끝까지 동기로 쓴다
function writeAll(data) {
  let offset = 0;
  while (offset < data.length) {
    try {
      offset += writeSync(1, data, offset);
    } catch (error) {
      if (error.code !== 'EAGAIN') return;
    }
  }
}

// 읽기만 요청인가. 서버와 같은 규칙이다(Rust 코어의 classify, 같은 꼴의 isReadOnlyPrompt) — 붙여 넣은 요청의 감싸개를 더 벗길 것이 없을 때까지 벗기며 단계마다 본다
function readOnlyPrompt() {
  try {
    const prompt = JSON.parse(body.toString('utf8')).prompt;
    if (typeof prompt !== 'string') return false;
    let current = prompt;
    for (let step = 0; step < 64; step += 1) {
      const next = current.replace(new RegExp("<pasted_content(?:\\s+id=\"[^\"]*\")?>\\r?\\n?", 'g'), '').replace(new RegExp("\\r?\\n?</pasted_content(?:\\s+id=\"[^\"]*\")?>", 'g'), '');
      if (next.normalize('NFC').replace(new RegExp("^[\\s\\u200b-\\u200f\\u2060\\ufeff\\u202a-\\u202e\\u2066-\\u2069]+"), '').startsWith("[읽기만]")) return true;
      if (next === current) return false;
      current = next;
    }
    return true;
  } catch {
    return false;
  }
}

function unreachable(why) {
  if (event === 'ping') process.exit(1);
  // 읽기만 요청은 등록하지 못하면 보내지 않는다. 그냥 보내면 서버는 이 요청이 읽기만인 줄 모르고, 뒤따르는 쓰기 도구를 보통 요청의 것으로 받아 준다
  if (event === 'prompt' && readOnlyPrompt()) finish({ decision: 'block', reason: '[jangseung] 읽기만 요청을 등록하지 못해 보내지 않았습니다(' + why + '). 다시 보내 주세요.' });
  if (event === 'prompt') finish({ systemMessage: '[jangseung] 관문에 닿지 못했습니다(' + why + '). 이 요청의 변경은 검증되지 않고 체크포인트도 생기지 않습니다.' });
  if (event === 'pre-tool') finish({ hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'deny', permissionDecisionReason: '[jangseung] 관문에 닿지 못해(' + why + ') 파일을 바꿀 수 있는 도구를 막았습니다. 변경 전 기준을 잡을 수 없습니다.' } });
  if (event === 'read-guard') finish({ hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'deny', permissionDecisionReason: '[jangseung] 관문에 닿지 못해(' + why + ') 읽기 도구를 막았습니다. 이 호출이 스튜디오의 로컬 토큰 파일을 가리키지 않는지 확인하지 못했습니다.' } });
  finish();
}

if (!Object.hasOwn(TIMEOUT_SECONDS, event)) finish();
// 예외로 죽으면 출력 없이 1로 끝나고, CLI는 그것을 막지 않는 오류로 다룬다(막는 훅이 허용으로 풀린다). 관문에 닿지 못한 것과 같게 다룬다
process.on('uncaughtException', (error) => unreachable(error?.code ?? '예외'));
process.on('unhandledRejection', () => unreachable('예외'));
// 전체 시간 상한은 입력을 읽기 전부터 건다: CLI가 입력을 닫지 않거나 답을 조금씩 흘려도 CLI가 훅을 죽이기 전에 끝난다. 상태 줄은 원래 상태 줄의 출력을 기다린다
if (event !== 'statusline') setTimeout(() => unreachable('시간 초과'), Math.max(1, TIMEOUT_SECONDS[event] - 3) * 1000);
// 입력을 먼저 읽는다. 관문에 닿지 못했을 때도 요청 글을 보고 판단할 것이 있다(읽기만 요청)
const chunks = [];
for await (const chunk of process.stdin) chunks.push(chunk);
const body = Buffer.concat(chunks);

let base;
let token;
try {
  const address = JSON.parse(readFileSync(new URL('./b-studio-gateway.json', import.meta.url), 'utf8'));
  base = address.url;
  token = address.token;
} catch {
  // 아래에서 주소가 없는 것으로 다룬다
}
// 상태 줄(#920): 입력을 관문에 알리고(닿지 못해도 상관없다) 옆 파일에 적힌 사용자의 원래 상태 줄을 같은 입력으로 불러 그 출력을 낸다
if (event === 'statusline') {
  await new Promise((resolve) => {
    if (typeof base !== 'string' || typeof token !== 'string' || !base || !token) return resolve();
    try {
      const notice = http.request(new URL(base + '/statusline'), { method: 'POST', headers: { 'content-type': 'application/json', 'content-length': body.length, authorization: 'Bearer ' + token } }, (response) => {
        response.resume();
        response.on('end', resolve);
        response.on('error', resolve);
      });
      notice.setTimeout(1000, () => notice.destroy());
      notice.on('error', resolve);
      notice.end(body);
    } catch {
      resolve();
    }
  });
  let command;
  try {
    command = JSON.parse(readFileSync(new URL('./statusline.json', import.meta.url), 'utf8')).command;
  } catch {
    // 원래 상태 줄이 없다
  }
  if (typeof command !== 'string' || !command.trim()) process.exit(0);
  const line = spawn('/bin/sh', ['-c', command], { stdio: ['pipe', 'inherit', 'inherit'] });
  line.on('error', () => process.exit(0));
  line.on('exit', (code) => process.exit(code ?? 0));
  line.stdin.on('error', () => {});
  line.stdin.end(body);
  // 원래 상태 줄이 끝나면(exit) 끝난다. 그때까지 아래의 훅 처리로 내려가지 않는다
  await new Promise(() => {});
} else if (typeof base !== 'string' || typeof token !== 'string' || !base || !token) unreachable('관문의 주소를 읽지 못했습니다');

let url;
try {
  url = new URL(base + '/' + event);
} catch {
  unreachable('관문의 주소를 읽지 못했습니다');
}
if (event !== 'statusline') send();

function send() {
const request = http.request(url, { method: 'POST', headers: { 'content-type': 'application/json', 'content-length': body.length, authorization: 'Bearer ' + token } }, (response) => {
  const parts = [];
  response.on('data', (part) => parts.push(part));
  response.on('error', () => unreachable('응답이 끊겼습니다'));
  response.on('end', () => {
    if (response.statusCode !== 200) unreachable('HTTP ' + response.statusCode);
    let answer;
    try {
      answer = JSON.parse(Buffer.concat(parts).toString('utf8'));
    } catch {
      unreachable('응답을 읽지 못했습니다');
    }
    // 객체가 아닌 답(null, 배열, 숫자…)은 CLI가 결정으로 읽지 못해 막는 훅이 허용으로 풀린다. 관문의 답은 늘 객체다
    if (answer === null || typeof answer !== 'object' || Array.isArray(answer)) unreachable('응답이 객체가 아닙니다');
    finish(answer);
  });
});
// 훅의 상한보다 조금 먼저 끊는다. CLI가 훅을 죽이기 전에 스스로 끝나야 출력이 남는다
request.setTimeout(Math.max(1, TIMEOUT_SECONDS[event] - 3) * 1000, () => request.destroy(new Error('시간 초과')));
// 위의 시간 제한은 소켓이 조용한 시간이다(답을 조금씩 흘리면 계속 미뤄진다). 전체 시간 상한은 맨 위에서 건다
request.on('error', (error) => unreachable(error.code ?? error.message));
request.end(body);
}
