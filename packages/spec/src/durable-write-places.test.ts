import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { expect, it } from 'vitest';

const ROOT = path.resolve(import.meta.dirname, '../../..');

/** 저장 파일의 이름을 직접 바꾸는 자리와 `durable-write.ts`를 쓰지 않는 까닭 */
const OWN_RENAME: Record<string, string> = {
  'packages/spec/src/durable-write.ts': '이 함수 자신',
  'apps/studio/lib/server/claude-trust.ts': '바꾸기 직전에 다른 프로세스가 고쳤는지 다시 본다. 디스크에 내리는 것은 syncContent로 한다',
  'apps/studio/lib/server/phone/state.ts': '깨진 기기 목록을 옆으로 옮긴다(쓰기가 아니다)',
  'apps/studio/lib/server/session-terminal-scrollback.ts': '화면 꼬리. 자주 쓰고, 잃으면 빈 화면으로 시작한다',
  'apps/studio/lib/server/explore-qa-run-file.ts': '실험 기능의 마지막 실행. 잃으면 다시 돌린다',
  'apps/studio/lib/server/local-token.ts': '서버를 띄울 때마다 새로 만든다',
  'apps/cli/src/desk/remote-store.ts': '원격 로그인 쿠키. 잃으면 다시 로그인한다',
  'apps/cli/src/desk/shell-integration.ts': '칸을 열 때마다 새로 쓴다',
  'apps/cli/src/features.ts': '서버를 띄울 때마다 새로 쓴다',
  'apps/cli/src/install-mode.ts': '예제 폴더의 사본',
  'apps/cli/src/update-check.ts': '새 판을 마지막으로 본 때. 잃으면 다시 묻는다',
  'packages/agent/src/database-branches.ts': '체크포인트의 DB 덤프. 크기가 커서 따로 정한다',
  'packages/sandbox/src/docker/agent-terminal.ts': '터미널을 열 때마다 새로 쓰는 관문 설정',
};

it('저장 파일의 이름을 직접 바꾸는 자리는 까닭을 적은 곳뿐이다(ADR-388)', () => {
  const files = execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard', 'apps/cli/src', 'apps/studio/lib', 'apps/studio/app', 'packages/*/src/*.ts'], { cwd: ROOT, encoding: 'utf8' })
    .split('\n')
    .filter((file) => file.endsWith('.ts') && !file.endsWith('.test.ts'));
  const found = files.filter((file) => /(?<![\w.#])rename(?:Sync)?\(/.test(readFileSync(path.join(ROOT, file), 'utf8').replace(/^\s*(?:async )?rename\(.*\{$/gm, '')));
  expect(found.sort()).toEqual(Object.keys(OWN_RENAME).sort());
});

/** 시험으로는 fsync를 볼 수 없는 자리. 쓰기 → 디스크에 내리기 → 이름 바꾸기의 차례를 글자로 본다 */
it.each([
  ['apps/studio/lib/server/claude-trust.ts', 'await out.writeFile(', 'await syncContent(out)', 'await rename(temp, before.real)'],
  ['crates/jangseung-session/src/store.rs', 'handle.write_all(bytes)', 'sync_content(&handle)', 'fs::rename(&temp, file)'],
  ['crates/jangseung-server/src/engine/project_registry.rs', 'handle.write_all(text.as_bytes()).and_then', 'sync_content(&handle)', 'std::fs::rename(&temporary, file)'],
])('%s는 이름을 바꾸기 전에 내용을 디스크에 내린다', (file, ...steps) => {
  const text = readFileSync(path.join(ROOT, file), 'utf8');
  const at = steps.map((step) => text.indexOf(step));
  expect(Math.min(...at)).toBeGreaterThanOrEqual(0);
  expect(at).toEqual([...at].sort((a, b) => a - b));
});
