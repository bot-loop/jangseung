/**
 * 터미널 화면 꼬리(ADR-368, #1940)의 벡터 생성기. 기대값은 진짜 `@xterm/headless`와 진짜 `prepareScrollback`·`loadScrollbackReplay`가 만든다. 손으로 쓰지 않는다.
 *
 * - `screen`: 사례마다 출력 조각과 크기 바꾸기를 차례로 헤드리스 터미널(cols·rows·scrollback 3000)에 먹이고 `#screenText`의 글을 적는다.
 *   `#screenText`는 비공개 메서드라 불러 쓸 수 없다. 그 글을 아래 `screenText`에 그대로 옮겼고, 시작할 때 `session-terminal-scrollback.ts`의 해당 메서드 글이 `PINNED`의 해시와 같은지 확인해 아니면 멈춘다.
 *   각 사례는 출력을 한 덩어리로 먹인 판과 일곱 바이트씩 잘라 먹인 판(`·조각`)을 함께 만든다(덩어리 경계에서 시퀀스·글자·출력 묶음이 갈라지는 경우를 본다).
 *   크기 바꾸기 앞에서는 앞선 출력이 해석되기를 기다린다(진짜 서버는 쓰기가 비동기라 크기 바꾸기가 먼저 적용될 수 있다. Rust는 도착 순서대로 적용한다. ADR-368).
 * - `prepare`: `prepareScrollback`(가림 함수는 아무것도 가리지 않는 함수). 보이지 않는 문자·상한 경계·한 줄이 상한보다 큼·빈 글·가리지 못함.
 * - `replay`: `loadScrollbackReplay`가 임시 폴더의 파일을 읽어 만든 (재생 바이트, 씨앗). 크기 상한 경계.
 *
 * 실행(저장소 루트): pnpm exec tsx --tsconfig apps/studio/tsconfig.json crates/jangseung-server/tests/vectors/gen-terminal-scrollback-vectors.ts
 * 임시 폴더만 쓴다. 진짜 docker·모델·네트워크를 쓰지 않는다.
 */
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { loadScrollbackReplay, prepareScrollback, SCROLLBACK_MARK, SCROLLBACK_MAX_BYTES } from '../../../../apps/studio/lib/server/session-terminal-scrollback';

const require = createRequire(import.meta.url);
const { Terminal } = require('@xterm/headless') as typeof import('@xterm/headless');

const OUT = process.env.VECTOR_OUT ?? path.join(import.meta.dirname, 'terminal-scrollback-vectors.json');
const SOURCE = path.join(import.meta.dirname, '../../../../apps/studio/lib/server/session-terminal-scrollback.ts');

// ── 드리프트 보호 ──
const source = readFileSync(SOURCE, 'utf8');
const screenMethod = (() => {
  const start = source.indexOf('  #screenText(): string {');
  const end = source.indexOf('\n  }\n', start);
  if (start < 0 || end < 0) throw new Error('#screenText를 찾지 못했습니다');
  return source.slice(start, end + 5);
})();
const PINNED_SCREEN_TEXT = 'c7392eee9e4fbc1e10895fb28dc81d2085d7715b4a24f304df84bbf0cedae3c3';
const screenHash = createHash('sha256').update(screenMethod).digest('hex');
if (process.env.PRINT_HASH) console.log(`#screenText 해시 ${screenHash}`);
if (screenHash !== PINNED_SCREEN_TEXT) {
  console.error(`session-terminal-scrollback.ts의 #screenText가 바뀌었습니다(해시 ${screenHash}). 아래 screenText를 옮기고 Rust 해석기를 고친 뒤 PINNED_SCREEN_TEXT를 갱신하세요`);
  process.exit(1);
}
for (const needle of ['const SCROLLBACK_LINES = 3_000;', "scrollback: SCROLLBACK_LINES, allowProposedApi: true"]) {
  if (!source.includes(needle)) throw new Error(`session-terminal-scrollback.ts에서 "${needle}"를 찾지 못했습니다`);
}

type HeadlessTerminal = InstanceType<typeof Terminal>;
/** `ScrollbackKeeper.#screenText`를 그대로 옮겼다(PINNED_SCREEN_TEXT가 원본이 바뀌면 멈춘다) */
function screenText(term: HeadlessTerminal): string {
  const buffer = term.buffer.active.type === 'normal' ? term.buffer.active : term.buffer.normal;
  const lines: string[] = [];
  for (let index = 0; index < buffer.length; index += 1) {
    const line = buffer.getLine(index);
    if (!line) continue;
    const continues = buffer.getLine(index + 1)?.isWrapped === true;
    const text = line.translateToString(!continues);
    if (line.isWrapped && lines.length > 0) lines[lines.length - 1] += text;
    else lines.push(text);
  }
  while (lines.length > 0 && lines.at(-1)!.trim() === '') lines.pop();
  return lines.join('\n');
}

// ── 사례 ──
type Step = { w: string } | { r: [number, number] };
interface Case {
  name: string;
  cols: number;
  rows: number;
  steps: Step[];
}
const E = '\x1b';
const cases: Case[] = [];
const add = (name: string, cols: number, rows: number, ...steps: Array<string | [number, number]>): void => {
  cases.push({ name, cols, rows, steps: steps.map((step) => (typeof step === 'string' ? { w: Buffer.from(step, 'utf8').toString('base64') } : { r: step })) });
};
const addBytes = (name: string, cols: number, rows: number, ...chunks: number[][]): void => {
  cases.push({ name, cols, rows, steps: chunks.map((bytes) => ({ w: Buffer.from(bytes).toString('base64') })) });
};

add('단순 줄', 20, 5, 'hello\r\nworld\r\n');
add('LF만 쓰면 계단', 20, 5, 'a\nb\nc');
add('끝의 빈 줄과 중간 빈 줄', 20, 6, 'a\r\n\r\n\r\nb  \r\n\r\n\r\n');
add('오른쪽 공백 다듬기', 12, 4, 'abc   \r\n   x   \r\n');
add('딱 cols 길이 뒤 줄바꿈', 10, 5, '0123456789\r\nnext');
add('cols보다 하나 많음', 10, 5, '0123456789A\r\nnext');
add('딱 cols 길이에서 끝', 10, 5, '0123456789');
add('두 번 이어짐', 10, 5, 'abcdefghijklmnopqrstuvwxy\r\nz');
add('이어진 줄 위에 덮어쓰기', 10, 5, 'abcdefghijklmno\rXY');
add('이어진 줄 끝 공백 보존', 10, 5, 'abcdefghi \x1b[1Ccd');
add('CR 덮어쓰기', 20, 3, '10%\r20%\r30%');
add('백스페이스 덮어쓰기', 20, 3, 'abc\bX\b\bYZ');
add('BEL·NUL·DEL 무시', 20, 3, 'a\x07b\x00c\x7fd');
add('커서 왼쪽 이동 덮어쓰기', 20, 3, 'abcdef\x1b[3Dxy');
add('CUP 덮어쓰기', 20, 5, 'one\r\ntwo\r\nthree\x1b[2;2HXX');
add('홈으로 가서 덮어쓰기', 20, 5, 'aaaa\r\nbbbb\x1b[Hzz');
add('CUU·CUD', 20, 6, 'a\r\nb\r\nc\x1b[2Ax\x1b[3By');
add('CNL·CPL·CHA·VPA·HPA', 20, 6, 'abc\x1b[2Edef\x1b[1Fghi\x1b[5Gjkl\x1b[4;1H\x1b[3dmno\x1b[5`pq');
add('매개변수가 65535를 넘는 CUF', 20, 3, 'ab\x1b[70000Ccd');
add('매개변수가 65535를 넘는 CUP', 20, 4, 'one\r\ntwo\x1b[99999;99999Hx');
add('매개변수가 65535를 넘는 CUU', 20, 4, 'one\r\ntwo\x1b[100000Ax');
// 큰 반복 수(커밋 보안 검토): 영역 높이를 넘는 SU·SD·IL·DL은 영역 높이만큼과 같다
const lines6 = 'l1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6';
add('큰 SU는 영역을 비운다', 10, 6, `${lines6}\x1b[2;5r\x1b[65535S`);
add('큰 SD는 영역을 비운다', 10, 6, `${lines6}\x1b[2;5r\x1b[65535T`);
add('큰 IL은 커서부터 영역 끝을 비운다', 10, 6, `${lines6}\x1b[2;5r\x1b[3;1H\x1b[65535L`);
add('큰 DL은 커서부터 영역 끝을 비운다', 10, 6, `${lines6}\x1b[2;5r\x1b[3;1H\x1b[65535M`);
add('영역 없는 큰 SU', 10, 4, `${lines6}\x1b[65535S`);
add('영역 높이와 같은 SU와 하나 적은 SU', 10, 6, `${lines6}\x1b[2;5r\x1b[4S\r\n${lines6}\x1b[2;5r\x1b[3S`);
add('큰 REP', 12, 4, 'ab\x1b[65535b');
add('결합 문자 32개까지는 같다', 20, 3, `e${'\u0301'.repeat(31)}x`);
add('매개변수가 2^31을 넘는 ED', 20, 4, 'one\r\ntwo\x1b[99999999999J');
add('선택 지우기 DECSED', 20, 5, 'aaaa\r\nbbbb\r\ncccc\x1b[2;3H\x1b[?J');
add('선택 지우기 DECSEL', 20, 5, 'aaaa\r\nbbbb\x1b[2;3H\x1b[?K');
add('보호 속성 DECSCA 뒤 선택 지우기', 20, 5, 'aaaa\x1b[1"qbbbb\x1b[?2K');
add('ED0 커서 뒤 지우기', 20, 5, 'aaaa\r\nbbbb\r\ncccc\x1b[2;3H\x1b[J');
add('ED1 커서 앞 지우기', 20, 5, 'aaaa\r\nbbbb\r\ncccc\x1b[2;3H\x1b[1J');
add('ED2 전체 지우기', 20, 5, 'aaaa\r\nbbbb\x1b[2Jcc');
add('ED3 스크롤백 지우기', 10, 3, '1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[3J');
add('EL0·EL1·EL2', 20, 5, 'abcdefgh\x1b[4G\x1b[K\r\nabcdefgh\x1b[4G\x1b[1K\r\nabcdefgh\x1b[4G\x1b[2K');
add('줄 끝에서 EL0', 5, 5, 'abcdefgh\x1b[1;5H\x1b[K');
add('ECH·DCH·ICH', 20, 4, 'abcdefgh\x1b[3G\x1b[2X\r\nabcdefgh\x1b[3G\x1b[2P\r\nabcdefgh\x1b[3G\x1b[2@');
add('IL·DL', 20, 6, 'a\r\nb\r\nc\r\nd\x1b[2;1H\x1b[L\x1b[3;1H\x1b[M');
add('SGR 색', 30, 3, '\x1b[31mred\x1b[0m plain \x1b[1;38;5;208mbold\x1b[0m \x1b[48;2;1;2;3mbg\x1b[m');
add('SGR 콜론 구분', 30, 3, '\x1b[38:2::10:20:30mx\x1b[0my');
add('한글', 20, 4, '한글 테스트\r\n가나다라마바사');
add('한글이 줄 끝에 걸림', 5, 5, 'abcd가나다');
add('넓은 글자가 딱 맞음', 6, 4, 'ab가나다라');
add('전각 글자', 12, 3, 'ＡＢＣ１２３');
add('이모지', 20, 3, 'ok 😀 done 🎉 end');
add('이모지 ZWJ·변이 선택자', 20, 3, '👨‍👩‍👧 ❤️ ✌️ 🇰🇷');
add('결합 문자', 20, 3, 'é ä 가゙ x');
add('결합 문자가 줄 첫머리', 20, 3, '́abc\r\ń');
add('결합 문자가 줄 끝에서 넓어짐', 4, 3, 'abc̃d');
add('넓은 글자의 둘째 칸 덮어쓰기', 20, 3, '가나다\x1b[2Gx');
add('넓은 글자의 첫째 칸 덮어쓰기', 20, 3, '가나다\x1b[1Gx');
add('넓은 글자 지우기', 20, 3, '가나다\x1b[2G\x1b[K');
add('넓은 글자 DCH', 20, 3, '가나다\x1b[2G\x1b[P');
add('넓은 글자 ICH', 20, 3, '가나다\x1b[2G\x1b[@');
add('넓은 글자 ECH', 20, 3, '가나다\x1b[1G\x1b[1X');
add('넓은 글자 삽입 모드', 6, 3, '가나\x1b[1G\x1b[4hxy');
add('탭', 30, 3, 'a\tb\tc\r\n1234567\t8');
add('탭 설정과 지움', 30, 3, '\x1b[3g\x1b[5G\x1bH\x1b[10G\x1bH\r\na\tb\tc');
add('CHT·CBT', 30, 3, '\x1b[2Ia\x1b[Zb');
add('대체 화면 들어가고 나옴', 20, 5, 'before\r\n\x1b[?1049hALT TEXT\x1b[?1049lafter');
add('대체 화면에 머무름', 20, 5, 'before\r\n\x1b[?1049hALT TEXT\r\nmore');
add('대체 화면 47·1047', 20, 5, 'one\r\n\x1b[?47hX\x1b[?47l\x1b[?1047hY\x1b[?1047l');
add('대체 화면 전체 지우기 뒤 머무름', 20, 5, 'keep\r\n\x1b[?1049h\x1b[2J\x1b[Hfull screen ui');
add('대체 화면에서 스크롤', 10, 3, 'start\r\n\x1b[?1049h1\r\n2\r\n3\r\n4\r\n5');
add('커서 저장·복원 DECSC·DECRC', 20, 4, 'abc\x1b7\r\nxyz\x1b8Q');
add('커서 저장·복원 CSI s·u', 20, 4, 'abc\x1b[s\r\nxyz\x1b[uQ');
add('스크롤 영역과 LF', 10, 5, '1\r\n2\r\n3\r\n4\r\n5\x1b[2;4r\x1b[4;1H\nA\nB\nC');
add('스크롤 영역 맨 위가 0', 10, 5, 'a\r\nb\r\nc\r\nd\r\ne\x1b[1;3r\x1b[3;1H\nx\ny');
add('SU·SD', 10, 4, 'a\r\nb\r\nc\r\nd\x1b[2S\x1b[1T');
add('IND·RI·NEL', 10, 4, 'a\x1bDb\x1bEc\x1bM\x1bMd');
add('영역 위에서 RI', 10, 4, 'a\r\nb\r\nc\r\nd\x1b[2;3r\x1b[2;1H\x1bMX');
add('3000줄을 넘는 스크롤백', 20, 24, ...[Array.from({ length: 3200 }, (_, i) => `line ${i + 1}`).join('\r\n')]);
add('스크롤백 경계 바로 안', 20, 24, ...[Array.from({ length: 3024 }, (_, i) => `row ${i + 1}`).join('\r\n')]);
add('스크롤백 경계 하나 넘음', 20, 24, ...[Array.from({ length: 3026 }, (_, i) => `row ${i + 1}`).join('\r\n')]);
add('긴 줄이 스크롤백으로 밀림', 10, 3, 'abcdefghijklmnopqrstuvwxyz\r\n1\r\n2\r\n3\r\n4');
add('이어진 줄이 위에서 잘림', 4, 3, 'abcdefghijklmnop\r\n1\r\n2');
add('크기 줄이기 뒤 이어짐', 20, 5, 'abcdefghijklmnopqrst\r\nshort\r\n', [10, 5]);
add('크기 늘리기 뒤 합쳐짐', 10, 5, 'abcdefghijklmnopqrst\r\nshort\r\n', [30, 5]);
add('크기 줄였다 늘리기', 20, 5, 'abcdefghijklmnopqrst\r\nx\r\n', [8, 5], [20, 5]);
add('크기를 바꾼 뒤 더 쓰기', 20, 4, 'abcdefghijklmnopqrst\r\n', [10, 4], 'tail text that wraps around');
add('행만 줄이기', 10, 6, '1\r\n2\r\n3\r\n4\r\n5\r\n', [10, 3]);
add('행만 늘리기', 10, 3, '1\r\n2\r\n3\r\n4\r\n5', [10, 6]);
add('행 늘리기가 스크롤백을 끌어옴', 10, 3, '1\r\n2\r\n3\r\n4\r\n5\r\n6', [10, 6], 'X');
add('넓은 글자 줄이기', 10, 4, '가나다라마바사아자\r\n', [7, 4]);
add('넓은 글자 늘리기', 7, 4, '가나다라마바사아자\r\n', [10, 4]);
add('커서가 이어진 줄에 있을 때 크기 줄이기', 20, 4, 'abcdefghijklmnopqrstuvwxyz', [10, 4]);
add('같은 크기 바꾸기', 10, 3, 'hello\r\n', [10, 3], 'x');
add('작은 크기', 4, 2, 'ab\r\ncd\r\nef\r\ngh');
add('크기 바꾸기 뒤 대체 화면', 10, 4, 'abc\r\n\x1b[?1049hxyz', [20, 6], '\x1b[?1049lend');
add('DEC 선 그리기', 20, 4, '\x1b(0lqqk\r\nx  x\r\nmqqj\x1b(B ok');
add('영국 문자 집합·SO·SI', 20, 4, '\x1b(A#\x1b(B# \x0e\x1b)0lq\x0fz');
add('삽입 모드', 20, 3, 'abcdef\x1b[1G\x1b[4hXY\x1b[4lZ');
add('자동 줄바꿈 끄기', 5, 3, '\x1b[?7labcdefgh\x1b[?7hxyz');
add('원점 모드', 10, 6, '\x1b[2;4r\x1b[?6h\x1b[1;1HA\x1b[?6l\x1b[1;1HB');
add('반대 줄바꿈 백스페이스', 5, 4, '\x1b[?45habcdefg\r\x08\x08X');
add('REP 반복', 20, 3, 'ab\x1b[3bc\x1b[2b');
add('REP가 한글을 반복', 20, 3, '가\x1b[2b나');
add('전체 초기화 ESC c', 20, 4, 'old\r\n\x1bcnew');
add('부드러운 초기화', 20, 4, 'old\x1b[?7l\x1b[!pabcdefghijklmnopqrstuvwxyz');
add('화면 정렬 패턴', 5, 3, '\x1b#8');
add('OSC 제목(BEL·ST)', 20, 3, 'a\x1b]0;title\x07b\x1b]2;title2\x1b\\c');
add('OSC 하이퍼링크', 30, 3, '\x1b]8;;https://example.com\x07link\x1b]8;;\x07 after');
add('DCS·APC 건너뜀', 20, 3, 'a\x1bP$qm\x1b\\b\x1b_apc data\x1b\\c');
add('취소 CAN·SUB', 20, 3, 'a\x1b[3\x18bc\x1b[4\x1ad');
add('시퀀스 중간의 줄바꿈', 20, 3, 'a\x1b[3\nb');
add('문자 모드 DECSET 알림류 무시', 20, 3, '\x1b[?25l\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?2026hhi\x1b[?25h');
add('커서 모양·장치 질의 무시', 20, 3, 'a\x1b[2 q\x1b[c\x1b[>c\x1b[6nb\x1b[5nc');
add('열 삽입·삭제', 20, 4, 'abcdefgh\x1b[3G\x1b[2\'}\x1b[1\'~');
add('열 밀기 SL·SR', 20, 4, 'abcdefgh\x1b[2 @\r\nabcdefgh\x1b[2 A');
add('잘못된 UTF-8 건너뜀', 20, 3, 'a\xff\xfeb');
add('Ink형 다시 그리기', 40, 12, `${E}[?25l┌──────────┐\r\n│ 안녕 Ink │\r\n└──────────┘\r\n${E}[3A${E}[2K${E}[1B${E}[2K${E}[1B${E}[2K${E}[2A${E}[G┌──────────┐\r\n│ 다시 그림 │\r\n└──────────┘\r\n${E}[?25h`);
add('Ink형 반복 갱신', 30, 8, ...Array.from({ length: 5 }, (_, i) => `${i === 0 ? '' : `${E}[2A${E}[2K${E}[1B${E}[2K${E}[1A${E}[G`}status ${i}\r\n> typing${'.'.repeat(i)}\r\n`));
add('색과 이동이 섞인 코딩 CLI 조각', 60, 10, `${E}[1m●${E}[22m ${E}[38;5;246mBash${E}[39m(ls -la)\r\n  ⎿  ${E}[2mtotal 8${E}[22m\r\n${E}[2K${E}[1A${E}[2K${E}[G✻ 생각 중… (3s)${E}[2K\r\n`);
add('줄 단위 긴 출력', 80, 24, 'x'.repeat(1000) + '\r\n' + '가'.repeat(100) + '\r\nend');
add('작은 화면 많은 줄', 10, 3, Array.from({ length: 10 }, (_, i) => `n${i}`).join('\r\n'));
add('크기 늘린 뒤 탭 위치', 10, 3, 'a\tb', [30, 3], '\r\nc\td\te');

// 덩어리 경계 사례(바이트 단위)
const hangul = Buffer.from('가나', 'utf8');
addBytes('UTF-8 글자가 덩어리 경계에서 잘림', 20, 3, [...hangul.subarray(0, 1)], [...hangul.subarray(1, 4)], [...hangul.subarray(4)]);
addBytes('4바이트 글자가 경계에서 잘림', 20, 3, [0xf0, 0x9f], [0x98, 0x80, 0x41]);
addBytes('잘린 글자 뒤에 잘못된 바이트', 20, 3, [0xe3, 0x81], [0x41, 0x42]);
addBytes('BOM은 버림', 20, 3, [0x61, 0xef, 0xbb, 0xbf, 0x62]);
addBytes('긴 인코딩과 서로게이트는 버림', 20, 3, [0xc0, 0x80, 0x61, 0xed, 0xa0, 0x80, 0x62]);
addBytes('이어짐 바이트만 홀로', 20, 3, [0x80, 0x61, 0xbf, 0x62]);
addBytes('0xF8 이상 바이트', 20, 3, [0xf8, 0x61, 0xff, 0x62]);
addBytes('이스케이프 시퀀스가 덩어리 경계에서 잘림', 20, 3, [0x61, 0x1b], [0x5b, 0x31], [0x3b, 0x32, 0x48, 0x62]);
add('8비트 C1 NEL·IND·HTS', 20, 4, 'a\u0085b\u0084c\u0088');
add('8비트 C1 CSI', 20, 3, 'a\u009b2Jb');
add('8비트 C1 OSC', 20, 3, 'a\u009d0;t\u0007b');

// ── 무작위 사례(고정된 씨앗이라 늘 같다) ──
let seed = 20261219;
const rand = (n: number): number => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return Math.floor((seed / 0x100000000) * n);
};
const pick = <T,>(items: readonly T[]): T => items[rand(items.length)]!;
const num = (max: number): string => (rand(4) === 0 ? '' : String(rand(max) + (rand(6) === 0 ? 0 : 1)));
const words = ['hello', 'world', 'abc', 'x', '한글', '가나다', '😀', '❤️', 'e\u0301', '가\u3099', 'ＡＢ', '─│┌', 'lorem ipsum dolor', '0123456789', '  ', '\u200b', 'ñ', '漢字'];
const motion = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'f', 'd', 'e', 'a', '`'];
const edit = ['J', 'K', 'L', 'M', 'P', 'X', '@', 'S', 'T', 'I', 'Z', 'b'];
const escapes = ['\x1b7', '\x1b8', '\x1bD', '\x1bE', '\x1bM', '\x1b[s', '\x1b[u', '\x1b[?7l', '\x1b[?7h', '\x1b[4h', '\x1b[4l', '\x1b[?6h', '\x1b[?6l', '\x1b[?45h', '\x1b[?45l', '\x1b[?1049h', '\x1b[?1049l', '\x1b[?47h', '\x1b[?47l', '\x1b[?1047h', '\x1b[?1047l', '\x1b(0', '\x1b(B', '\x0e', '\x0f', '\x1bH', '\x1b[g', '\x1b[3g', '\x1b[!p', '\x1b[31m', '\x1b[0m', '\x1b[?25l', '\x1b]0;t\x07', '\x1b[1;1r', '\x1b[r'];
const controls = ['\r\n', '\r\n', '\n', '\r', '\b', '\t', '\r\n'];
function fuzzSteps(): Array<string | [number, number]> {
  const steps: Array<string | [number, number]> = [];
  let pending = '';
  const total = 20 + rand(60);
  for (let i = 0; i < total; i += 1) {
    const roll = rand(20);
    if (roll < 6) pending += pick(words);
    else if (roll < 9) pending += pick(controls);
    else if (roll < 12) pending += `\x1b[${num(8)}${rand(5) === 0 ? `;${num(30)}` : ''}${pick(motion)}`;
    else if (roll < 15) pending += `\x1b[${num(6)}${pick(edit)}`;
    else if (roll < 17) pending += `\x1b[${num(8)};${num(12)}r`;
    else if (roll < 19) pending += pick(escapes);
    else {
      steps.push(pending);
      pending = '';
      steps.push([2 + rand(28), 1 + rand(12)]);
    }
  }
  steps.push(pending);
  return steps.filter((step) => step !== '');
}
for (let index = 0; index < 300; index += 1) add(`무작위 ${index + 1}`, 4 + rand(24), 2 + rand(10), ...fuzzSteps());

// ── 만들기 ──
async function run(spec: Case, chunk: number | undefined): Promise<string> {
  const term = new Terminal({ cols: spec.cols, rows: spec.rows, scrollback: 3000, allowProposedApi: true });
  const flush = () => new Promise<void>((resolve) => term.write('', resolve));
  for (const step of spec.steps) {
    if ('r' in step) {
      await flush();
      term.resize(step.r[0], step.r[1]);
      continue;
    }
    const bytes = Buffer.from(step.w, 'base64');
    if (chunk === undefined) term.write(bytes);
    else for (let at = 0; at < bytes.length; at += chunk) term.write(bytes.subarray(at, at + chunk));
  }
  await flush();
  const text = screenText(term);
  term.dispose();
  return text;
}

const screen: Array<Case & { expected: string; chunk?: number }> = [];
for (const spec of cases) {
  screen.push({ ...spec, expected: await run(spec, undefined) });
  // 덩어리 판은 바이트가 많은 사례에서는 만들지 않는다(파일 크기)
  const total = spec.steps.reduce((sum, step) => sum + ('w' in step ? step.w.length : 0), 0);
  if (total < 4000) screen.push({ ...spec, name: `${spec.name}·조각`, chunk: 7, expected: await run(spec, 7) });
}

// ── prepare ──
const identity = (text: string): string => text;
const prepareInputs: Array<{ name: string; text: string; maxBytes?: number }> = [
  { name: '단순', text: 'a\nb\nc' },
  { name: '빈 글', text: '' },
  { name: '줄바꿈만', text: '\n\n' },
  { name: 'CRLF와 CR을 LF로', text: 'a\r\nb\rc' },
  { name: '보이지 않는 문자와 제어 문자를 뺌', text: 'a​b‮c⁦d﻿e\u0007f\u0000g\u001bh' },
  { name: '탭과 줄바꿈은 남음', text: 'a\tb\nc' },
  { name: '글자 사이의 보이지 않는 문자가 비밀 값을 쪼갬', text: `token sk-​${'a'.repeat(20)} end` },
  { name: '비밀 값 가림 모양들', text: 'ghp_' + 'A'.repeat(36) + '\nAKIA' + 'B'.repeat(16) + '\npassword=hunter2\nAuthorization: Bearer abcdefghijkl\nhttps://user:pw@example.com/x' },
  { name: '끝 표시만 남은 개인 키는 쓰지 않음', text: 'junk\n-----END RSA PRIVATE KEY-----\nrest' },
  { name: '개인 키가 통째로 있으면 가림', text: '-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----\nafter' },
  { name: '상한 딱 맞음', text: 'aaaa\nbbbb\ncccc', maxBytes: 15 },
  { name: '상한보다 1 작음', text: 'aaaa\nbbbb\ncccc', maxBytes: 14 },
  { name: '상한보다 1 큼', text: 'aaaa\nbbbb\ncccc', maxBytes: 16 },
  { name: '꼬리만 남김', text: '1\n2\n3\n4\n5\n6\n7\n8', maxBytes: 7 },
  { name: '한 줄이 상한보다 큼', text: 'ok\n' + 'x'.repeat(50) + '\nlast', maxBytes: 20 },
  { name: '모든 줄이 상한보다 큼', text: 'x'.repeat(50), maxBytes: 20 },
  { name: '한글은 3바이트', text: '가나다\n라마바', maxBytes: 20 },
  { name: '한글 경계', text: '가나다\n라마바', maxBytes: 11 },
  { name: '이모지는 4바이트', text: '😀😀\n😀', maxBytes: 10 },
  { name: '빈 줄이 끝에 있음', text: 'a\n\n', maxBytes: 4 },
  { name: '가림 뒤에 자름', text: `${'x'.repeat(10)}\nsk-${'z'.repeat(30)}`, maxBytes: 20 },
];
const prepare = prepareInputs.map((input) => {
  const result = prepareScrollback(input.text, identity, input.maxBytes);
  return { ...input, expected: result ?? null };
});

// ── replay ──
const world = realpathSync(mkdtempSync(path.join(tmpdir(), 'sbvec-')));
const replayInputs: Array<{ name: string; content: string; repeat?: { unit: string; times: number } }> = [
  { name: '여러 줄', content: 'a\nb\nc\n' },
  { name: '끝의 빈 줄들은 뗌', content: 'a\n\n\n' },
  { name: '빈 파일', content: '' },
  { name: '공백 줄만', content: '\n\n\n' },
  { name: '글자 사이 보이지 않는 문자는 읽을 때도 뺌', content: 'a​b‮c\u0007d\n' },
  { name: '이어진 기록(이미 구분 줄이 있음)', content: `old\n${SCROLLBACK_MARK}\nnew\n` },
  { name: '한글', content: '한글 화면\n두 번째 줄\n' },
  { name: '상한 딱 맞음', content: '', repeat: { unit: `${'x'.repeat(1023)}\n`, times: 256 } },
  { name: '상한보다 1 큼', content: 'y', repeat: { unit: `${'x'.repeat(1023)}\n`, times: 256 } },
];
const replayResolved = await Promise.all(
  replayInputs.map(async (input, index) => {
    const dir = path.join(world, `r${index}`);
    mkdirSync(dir, { recursive: true });
    const file = path.join(dir, 'screen.txt');
    const content = input.repeat ? input.content + input.repeat.unit.repeat(input.repeat.times) : input.content;
    writeFileSync(file, content);
    const loaded = await loadScrollbackReplay(file);
    return { ...input, size: Buffer.byteLength(content), expected: loaded ? { replay: loaded.replay.toString('base64'), seed: loaded.seed } : null };
  }),
);
rmSync(world, { recursive: true, force: true });

const out = { maxBytes: SCROLLBACK_MAX_BYTES, mark: SCROLLBACK_MARK, screen, prepare, replay: replayResolved };
writeFileSync(OUT, `${JSON.stringify(out, null, 1)}\n`);
console.log(`screen ${screen.length}, prepare ${prepare.length}, replay ${replayResolved.length}개를 ${OUT}에 썼습니다`);
