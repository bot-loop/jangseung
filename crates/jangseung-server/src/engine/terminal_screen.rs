//! 터미널 화면 해석기(ADR-368, #1940): 출력 바이트를 해석해 "화면의 글"(색·커서 이동 없는 줄)을 만든다. Node의 `session-terminal-scrollback.ts`가 쓰는
//! 헤드리스 xterm(`@xterm/headless` 6.0.0, `Terminal({ cols, rows, scrollback: 3000 })`)의 `#screenText`와 같은 글을 내는 것이 목표다.
//!
//! **고른 방식: 이스케이프 시퀀스 분해만 `vte`에 맡기고 화면 모델은 xterm.js의 소스(`InputHandler`·`Buffer`·`BufferLine`·`BufferReflow`·`UnicodeV6`)를 옮겨 직접 만들었다.**
//! `alacritty_terminal`은 일반 화면과 대체 화면 가운데 "대체 화면이 떠 있을 때 그 앞의 일반 화면"을 읽는 길이 없고(비활성 격자가 비공개), 늦은 줄바꿈·넓은 글자·크기 바꾸기 때의
//! 줄 합치기 규칙이 xterm과 달라 같은 글이 나온다고 믿을 수 없다. `vt100`은 크기를 바꿀 때 줄을 다시 합치지 않고 이어진 줄 표시를 스크롤백 밖에서만 준다.
//! 소스를 옮기면 같은 규칙을 같은 순서로 따르므로 다른 점이 생겨도 어디서인지 안다(아래 "xterm과 다른 점").
//!
//! **화면 글만 낸다.** 색(SGR)·커서 모양·마우스·제목·OSC·DCS는 해석하지 않고 건너뛴다(글에 영향이 없다). 마우스·응답 시퀀스에 답하지 않는다(PTY에 쓰지 않는다).
//!
//! xterm과 다른 점(알고 있는 것. 벡터 시험 `engine_terminal_scrollback.rs`가 고정한다: `DIFFERENT`·`DIFFERENT_EXACT`)
//! - 크기를 줄여 줄 수가 줄어든 뒤, xterm의 `CircularList.get(길이)`가 버려진 옛 줄을 돌려주어 공개 API의 `getLine(길이)?.isWrapped`가 참일 수 있다. 그러면 마지막 줄의 오른쪽 공백이 잘리지 않고 남는다.
//!   이 쪽은 줄 수를 정확히 지켜 마지막 줄을 자른다(차이는 마지막 줄 끝 공백뿐이다)
//! - 8비트 C1 제어(`U+0080..U+009F`)는 IND·NEL·HTS와 시퀀스 시작·끝(CSI·OSC·DCS·ST·SOS·PM·APC)만 7비트 짝으로 바꿔 읽는다(xterm은 이 밖의 C1도 "실행"하지만 화면 글에 영향이 없다).
//! - 매개변수는 65535에서 멈춘다(`vte`). xterm은 2^31-1이다. 커서 이동·지우기는 어차피 화면 크기로 잘려 벡터(65535 초과 CUF·CUP·CUU, 2^31 초과 ED)에서 같았다.
//! - 선택 지우기(DECSED·DECSEL)의 보호 속성(DECSCA)은 따르지 않는다(속성을 세지 않는다). 보호하지 않은 일반 칸에는 같다.
//! - 일부 문자 집합(영국 `A`·DEC 선 그리기 `0`만 있다. xterm.js도 이 둘만 안다)은 같다.
//!
//! 한 번에 하나의 스레드가 쓴다(잠금은 부른 쪽이 건다). 한 덩어리 쓰기는 입력 길이에 비례한다.

use std::collections::HashSet;
use std::sync::OnceLock;

/// 해석기가 들고 있는 줄 수의 상한(스크롤백, Node `SCROLLBACK_LINES`)
pub const SCROLLBACK_LINES: usize = 3_000;
const MIN_COLS: usize = 2;
const MIN_ROWS: usize = 1;
const TAB_WIDTH: usize = 8;
/// 한 칸이 들고 있는 코드 포인트 수의 상한(바탕 글자 포함). xterm은 끝없이 붙인다. 이 상한이 없으면 결합 문자를 쌓은 칸을 REP(`CSI n b`)로 되풀이할 때
/// 일이 `반복 수 × 칸 길이`로 부푼다(커밋 보안 검토). 넘는 결합 문자는 버린다 — xterm과 다른 점이다(시험으로 고정)
pub const MAX_CELL_CODEPOINTS: usize = 32;

// ───────────────────────── 글자 너비(xterm.js UnicodeV6) ─────────────────────────

const BMP_COMBINING: &[(u32, u32)] = &[
    (0x0300, 0x036F), (0x0483, 0x0486), (0x0488, 0x0489),
    (0x0591, 0x05BD), (0x05BF, 0x05BF), (0x05C1, 0x05C2),
    (0x05C4, 0x05C5), (0x05C7, 0x05C7), (0x0600, 0x0603),
    (0x0610, 0x0615), (0x064B, 0x065E), (0x0670, 0x0670),
    (0x06D6, 0x06E4), (0x06E7, 0x06E8), (0x06EA, 0x06ED),
    (0x070F, 0x070F), (0x0711, 0x0711), (0x0730, 0x074A),
    (0x07A6, 0x07B0), (0x07EB, 0x07F3), (0x0901, 0x0902),
    (0x093C, 0x093C), (0x0941, 0x0948), (0x094D, 0x094D),
    (0x0951, 0x0954), (0x0962, 0x0963), (0x0981, 0x0981),
    (0x09BC, 0x09BC), (0x09C1, 0x09C4), (0x09CD, 0x09CD),
    (0x09E2, 0x09E3), (0x0A01, 0x0A02), (0x0A3C, 0x0A3C),
    (0x0A41, 0x0A42), (0x0A47, 0x0A48), (0x0A4B, 0x0A4D),
    (0x0A70, 0x0A71), (0x0A81, 0x0A82), (0x0ABC, 0x0ABC),
    (0x0AC1, 0x0AC5), (0x0AC7, 0x0AC8), (0x0ACD, 0x0ACD),
    (0x0AE2, 0x0AE3), (0x0B01, 0x0B01), (0x0B3C, 0x0B3C),
    (0x0B3F, 0x0B3F), (0x0B41, 0x0B43), (0x0B4D, 0x0B4D),
    (0x0B56, 0x0B56), (0x0B82, 0x0B82), (0x0BC0, 0x0BC0),
    (0x0BCD, 0x0BCD), (0x0C3E, 0x0C40), (0x0C46, 0x0C48),
    (0x0C4A, 0x0C4D), (0x0C55, 0x0C56), (0x0CBC, 0x0CBC),
    (0x0CBF, 0x0CBF), (0x0CC6, 0x0CC6), (0x0CCC, 0x0CCD),
    (0x0CE2, 0x0CE3), (0x0D41, 0x0D43), (0x0D4D, 0x0D4D),
    (0x0DCA, 0x0DCA), (0x0DD2, 0x0DD4), (0x0DD6, 0x0DD6),
    (0x0E31, 0x0E31), (0x0E34, 0x0E3A), (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1), (0x0EB4, 0x0EB9), (0x0EBB, 0x0EBC),
    (0x0EC8, 0x0ECD), (0x0F18, 0x0F19), (0x0F35, 0x0F35),
    (0x0F37, 0x0F37), (0x0F39, 0x0F39), (0x0F71, 0x0F7E),
    (0x0F80, 0x0F84), (0x0F86, 0x0F87), (0x0F90, 0x0F97),
    (0x0F99, 0x0FBC), (0x0FC6, 0x0FC6), (0x102D, 0x1030),
    (0x1032, 0x1032), (0x1036, 0x1037), (0x1039, 0x1039),
    (0x1058, 0x1059), (0x1160, 0x11FF), (0x135F, 0x135F),
    (0x1712, 0x1714), (0x1732, 0x1734), (0x1752, 0x1753),
    (0x1772, 0x1773), (0x17B4, 0x17B5), (0x17B7, 0x17BD),
    (0x17C6, 0x17C6), (0x17C9, 0x17D3), (0x17DD, 0x17DD),
    (0x180B, 0x180D), (0x18A9, 0x18A9), (0x1920, 0x1922),
    (0x1927, 0x1928), (0x1932, 0x1932), (0x1939, 0x193B),
    (0x1A17, 0x1A18), (0x1B00, 0x1B03), (0x1B34, 0x1B34),
    (0x1B36, 0x1B3A), (0x1B3C, 0x1B3C), (0x1B42, 0x1B42),
    (0x1B6B, 0x1B73), (0x1DC0, 0x1DCA), (0x1DFE, 0x1DFF),
    (0x200B, 0x200F), (0x202A, 0x202E), (0x2060, 0x2063),
    (0x206A, 0x206F), (0x20D0, 0x20EF), (0x302A, 0x302F),
    (0x3099, 0x309A), (0xA806, 0xA806), (0xA80B, 0xA80B),
    (0xA825, 0xA826), (0xFB1E, 0xFB1E), (0xFE00, 0xFE0F),
    (0xFE20, 0xFE23), (0xFEFF, 0xFEFF), (0xFFF9, 0xFFFB)
];
const HIGH_COMBINING: &[(u32, u32)] = &[
    (0x10A01, 0x10A03), (0x10A05, 0x10A06), (0x10A0C, 0x10A0F),
    (0x10A38, 0x10A3A), (0x10A3F, 0x10A3F), (0x1D167, 0x1D169),
    (0x1D173, 0x1D182), (0x1D185, 0x1D18B), (0x1D1AA, 0x1D1AD),
    (0x1D242, 0x1D244), (0xE0001, 0xE0001), (0xE0020, 0xE007F),
    (0xE0100, 0xE01EF)
];


// ───────────────────────── 글자 너비(xterm.js addon-unicode11 0.9.0 UnicodeV11) ─────────────────────────
// 표는 `UnicodeV11.ts`에서 기계로 옮겼다(손으로 적지 않았다). 벡터(`gen-terminal-draft-vectors.ts`)가 모든 코드 포인트의 너비를 견준다

const V11_BMP_COMBINING: &[(u32, u32)] = &[
    (0x0300, 0x036F), (0x0483, 0x0489), (0x0591, 0x05BD),
    (0x05BF, 0x05BF), (0x05C1, 0x05C2), (0x05C4, 0x05C5),
    (0x05C7, 0x05C7), (0x0600, 0x0605), (0x0610, 0x061A),
    (0x061C, 0x061C), (0x064B, 0x065F), (0x0670, 0x0670),
    (0x06D6, 0x06DD), (0x06DF, 0x06E4), (0x06E7, 0x06E8),
    (0x06EA, 0x06ED), (0x070F, 0x070F), (0x0711, 0x0711),
    (0x0730, 0x074A), (0x07A6, 0x07B0), (0x07EB, 0x07F3),
    (0x07FD, 0x07FD), (0x0816, 0x0819), (0x081B, 0x0823),
    (0x0825, 0x0827), (0x0829, 0x082D), (0x0859, 0x085B),
    (0x08D3, 0x0902), (0x093A, 0x093A), (0x093C, 0x093C),
    (0x0941, 0x0948), (0x094D, 0x094D), (0x0951, 0x0957),
    (0x0962, 0x0963), (0x0981, 0x0981), (0x09BC, 0x09BC),
    (0x09C1, 0x09C4), (0x09CD, 0x09CD), (0x09E2, 0x09E3),
    (0x09FE, 0x09FE), (0x0A01, 0x0A02), (0x0A3C, 0x0A3C),
    (0x0A41, 0x0A42), (0x0A47, 0x0A48), (0x0A4B, 0x0A4D),
    (0x0A51, 0x0A51), (0x0A70, 0x0A71), (0x0A75, 0x0A75),
    (0x0A81, 0x0A82), (0x0ABC, 0x0ABC), (0x0AC1, 0x0AC5),
    (0x0AC7, 0x0AC8), (0x0ACD, 0x0ACD), (0x0AE2, 0x0AE3),
    (0x0AFA, 0x0AFF), (0x0B01, 0x0B01), (0x0B3C, 0x0B3C),
    (0x0B3F, 0x0B3F), (0x0B41, 0x0B44), (0x0B4D, 0x0B4D),
    (0x0B56, 0x0B56), (0x0B62, 0x0B63), (0x0B82, 0x0B82),
    (0x0BC0, 0x0BC0), (0x0BCD, 0x0BCD), (0x0C00, 0x0C00),
    (0x0C04, 0x0C04), (0x0C3E, 0x0C40), (0x0C46, 0x0C48),
    (0x0C4A, 0x0C4D), (0x0C55, 0x0C56), (0x0C62, 0x0C63),
    (0x0C81, 0x0C81), (0x0CBC, 0x0CBC), (0x0CBF, 0x0CBF),
    (0x0CC6, 0x0CC6), (0x0CCC, 0x0CCD), (0x0CE2, 0x0CE3),
    (0x0D00, 0x0D01), (0x0D3B, 0x0D3C), (0x0D41, 0x0D44),
    (0x0D4D, 0x0D4D), (0x0D62, 0x0D63), (0x0DCA, 0x0DCA),
    (0x0DD2, 0x0DD4), (0x0DD6, 0x0DD6), (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A), (0x0E47, 0x0E4E), (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC), (0x0EC8, 0x0ECD), (0x0F18, 0x0F19),
    (0x0F35, 0x0F35), (0x0F37, 0x0F37), (0x0F39, 0x0F39),
    (0x0F71, 0x0F7E), (0x0F80, 0x0F84), (0x0F86, 0x0F87),
    (0x0F8D, 0x0F97), (0x0F99, 0x0FBC), (0x0FC6, 0x0FC6),
    (0x102D, 0x1030), (0x1032, 0x1037), (0x1039, 0x103A),
    (0x103D, 0x103E), (0x1058, 0x1059), (0x105E, 0x1060),
    (0x1071, 0x1074), (0x1082, 0x1082), (0x1085, 0x1086),
    (0x108D, 0x108D), (0x109D, 0x109D), (0x1160, 0x11FF),
    (0x135D, 0x135F), (0x1712, 0x1714), (0x1732, 0x1734),
    (0x1752, 0x1753), (0x1772, 0x1773), (0x17B4, 0x17B5),
    (0x17B7, 0x17BD), (0x17C6, 0x17C6), (0x17C9, 0x17D3),
    (0x17DD, 0x17DD), (0x180B, 0x180E), (0x1885, 0x1886),
    (0x18A9, 0x18A9), (0x1920, 0x1922), (0x1927, 0x1928),
    (0x1932, 0x1932), (0x1939, 0x193B), (0x1A17, 0x1A18),
    (0x1A1B, 0x1A1B), (0x1A56, 0x1A56), (0x1A58, 0x1A5E),
    (0x1A60, 0x1A60), (0x1A62, 0x1A62), (0x1A65, 0x1A6C),
    (0x1A73, 0x1A7C), (0x1A7F, 0x1A7F), (0x1AB0, 0x1ABE),
    (0x1B00, 0x1B03), (0x1B34, 0x1B34), (0x1B36, 0x1B3A),
    (0x1B3C, 0x1B3C), (0x1B42, 0x1B42), (0x1B6B, 0x1B73),
    (0x1B80, 0x1B81), (0x1BA2, 0x1BA5), (0x1BA8, 0x1BA9),
    (0x1BAB, 0x1BAD), (0x1BE6, 0x1BE6), (0x1BE8, 0x1BE9),
    (0x1BED, 0x1BED), (0x1BEF, 0x1BF1), (0x1C2C, 0x1C33),
    (0x1C36, 0x1C37), (0x1CD0, 0x1CD2), (0x1CD4, 0x1CE0),
    (0x1CE2, 0x1CE8), (0x1CED, 0x1CED), (0x1CF4, 0x1CF4),
    (0x1CF8, 0x1CF9), (0x1DC0, 0x1DF9), (0x1DFB, 0x1DFF),
    (0x200B, 0x200F), (0x202A, 0x202E), (0x2060, 0x2064),
    (0x2066, 0x206F), (0x20D0, 0x20F0), (0x2CEF, 0x2CF1),
    (0x2D7F, 0x2D7F), (0x2DE0, 0x2DFF), (0x302A, 0x302D),
    (0x3099, 0x309A), (0xA66F, 0xA672), (0xA674, 0xA67D),
    (0xA69E, 0xA69F), (0xA6F0, 0xA6F1), (0xA802, 0xA802),
    (0xA806, 0xA806), (0xA80B, 0xA80B), (0xA825, 0xA826),
    (0xA8C4, 0xA8C5), (0xA8E0, 0xA8F1), (0xA8FF, 0xA8FF),
    (0xA926, 0xA92D), (0xA947, 0xA951), (0xA980, 0xA982),
    (0xA9B3, 0xA9B3), (0xA9B6, 0xA9B9), (0xA9BC, 0xA9BD),
    (0xA9E5, 0xA9E5), (0xAA29, 0xAA2E), (0xAA31, 0xAA32),
    (0xAA35, 0xAA36), (0xAA43, 0xAA43), (0xAA4C, 0xAA4C),
    (0xAA7C, 0xAA7C), (0xAAB0, 0xAAB0), (0xAAB2, 0xAAB4),
    (0xAAB7, 0xAAB8), (0xAABE, 0xAABF), (0xAAC1, 0xAAC1),
    (0xAAEC, 0xAAED), (0xAAF6, 0xAAF6), (0xABE5, 0xABE5),
    (0xABE8, 0xABE8), (0xABED, 0xABED), (0xFB1E, 0xFB1E),
    (0xFE00, 0xFE0F), (0xFE20, 0xFE2F), (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
];

const V11_HIGH_COMBINING: &[(u32, u32)] = &[
    (0x101FD, 0x101FD), (0x102E0, 0x102E0), (0x10376, 0x1037A),
    (0x10A01, 0x10A03), (0x10A05, 0x10A06), (0x10A0C, 0x10A0F),
    (0x10A38, 0x10A3A), (0x10A3F, 0x10A3F), (0x10AE5, 0x10AE6),
    (0x10D24, 0x10D27), (0x10F46, 0x10F50), (0x11001, 0x11001),
    (0x11038, 0x11046), (0x1107F, 0x11081), (0x110B3, 0x110B6),
    (0x110B9, 0x110BA), (0x110BD, 0x110BD), (0x110CD, 0x110CD),
    (0x11100, 0x11102), (0x11127, 0x1112B), (0x1112D, 0x11134),
    (0x11173, 0x11173), (0x11180, 0x11181), (0x111B6, 0x111BE),
    (0x111C9, 0x111CC), (0x1122F, 0x11231), (0x11234, 0x11234),
    (0x11236, 0x11237), (0x1123E, 0x1123E), (0x112DF, 0x112DF),
    (0x112E3, 0x112EA), (0x11300, 0x11301), (0x1133B, 0x1133C),
    (0x11340, 0x11340), (0x11366, 0x1136C), (0x11370, 0x11374),
    (0x11438, 0x1143F), (0x11442, 0x11444), (0x11446, 0x11446),
    (0x1145E, 0x1145E), (0x114B3, 0x114B8), (0x114BA, 0x114BA),
    (0x114BF, 0x114C0), (0x114C2, 0x114C3), (0x115B2, 0x115B5),
    (0x115BC, 0x115BD), (0x115BF, 0x115C0), (0x115DC, 0x115DD),
    (0x11633, 0x1163A), (0x1163D, 0x1163D), (0x1163F, 0x11640),
    (0x116AB, 0x116AB), (0x116AD, 0x116AD), (0x116B0, 0x116B5),
    (0x116B7, 0x116B7), (0x1171D, 0x1171F), (0x11722, 0x11725),
    (0x11727, 0x1172B), (0x1182F, 0x11837), (0x11839, 0x1183A),
    (0x119D4, 0x119D7), (0x119DA, 0x119DB), (0x119E0, 0x119E0),
    (0x11A01, 0x11A0A), (0x11A33, 0x11A38), (0x11A3B, 0x11A3E),
    (0x11A47, 0x11A47), (0x11A51, 0x11A56), (0x11A59, 0x11A5B),
    (0x11A8A, 0x11A96), (0x11A98, 0x11A99), (0x11C30, 0x11C36),
    (0x11C38, 0x11C3D), (0x11C3F, 0x11C3F), (0x11C92, 0x11CA7),
    (0x11CAA, 0x11CB0), (0x11CB2, 0x11CB3), (0x11CB5, 0x11CB6),
    (0x11D31, 0x11D36), (0x11D3A, 0x11D3A), (0x11D3C, 0x11D3D),
    (0x11D3F, 0x11D45), (0x11D47, 0x11D47), (0x11D90, 0x11D91),
    (0x11D95, 0x11D95), (0x11D97, 0x11D97), (0x11EF3, 0x11EF4),
    (0x13430, 0x13438), (0x16AF0, 0x16AF4), (0x16B30, 0x16B36),
    (0x16F4F, 0x16F4F), (0x16F8F, 0x16F92), (0x1BC9D, 0x1BC9E),
    (0x1BCA0, 0x1BCA3), (0x1D167, 0x1D169), (0x1D173, 0x1D182),
    (0x1D185, 0x1D18B), (0x1D1AA, 0x1D1AD), (0x1D242, 0x1D244),
    (0x1DA00, 0x1DA36), (0x1DA3B, 0x1DA6C), (0x1DA75, 0x1DA75),
    (0x1DA84, 0x1DA84), (0x1DA9B, 0x1DA9F), (0x1DAA1, 0x1DAAF),
    (0x1E000, 0x1E006), (0x1E008, 0x1E018), (0x1E01B, 0x1E021),
    (0x1E023, 0x1E024), (0x1E026, 0x1E02A), (0x1E130, 0x1E136),
    (0x1E2EC, 0x1E2EF), (0x1E8D0, 0x1E8D6), (0x1E944, 0x1E94A),
    (0xE0001, 0xE0001), (0xE0020, 0xE007F), (0xE0100, 0xE01EF),
];

const V11_BMP_WIDE: &[(u32, u32)] = &[
    (0x1100, 0x115F), (0x231A, 0x231B), (0x2329, 0x232A),
    (0x23E9, 0x23EC), (0x23F0, 0x23F0), (0x23F3, 0x23F3),
    (0x25FD, 0x25FE), (0x2614, 0x2615), (0x2648, 0x2653),
    (0x267F, 0x267F), (0x2693, 0x2693), (0x26A1, 0x26A1),
    (0x26AA, 0x26AB), (0x26BD, 0x26BE), (0x26C4, 0x26C5),
    (0x26CE, 0x26CE), (0x26D4, 0x26D4), (0x26EA, 0x26EA),
    (0x26F2, 0x26F3), (0x26F5, 0x26F5), (0x26FA, 0x26FA),
    (0x26FD, 0x26FD), (0x2705, 0x2705), (0x270A, 0x270B),
    (0x2728, 0x2728), (0x274C, 0x274C), (0x274E, 0x274E),
    (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2B1B, 0x2B1C),
    (0x2B50, 0x2B50), (0x2B55, 0x2B55), (0x2E80, 0x2E99),
    (0x2E9B, 0x2EF3), (0x2F00, 0x2FD5), (0x2FF0, 0x2FFB),
    (0x3000, 0x3029), (0x302E, 0x303E), (0x3041, 0x3096),
    (0x309B, 0x30FF), (0x3105, 0x312F), (0x3131, 0x318E),
    (0x3190, 0x31BA), (0x31C0, 0x31E3), (0x31F0, 0x321E),
    (0x3220, 0x3247), (0x3250, 0x4DBF), (0x4E00, 0xA48C),
    (0xA490, 0xA4C6), (0xA960, 0xA97C), (0xAC00, 0xD7A3),
    (0xF900, 0xFAFF), (0xFE10, 0xFE19), (0xFE30, 0xFE52),
    (0xFE54, 0xFE66), (0xFE68, 0xFE6B), (0xFF01, 0xFF60),
    (0xFFE0, 0xFFE6),
];

const V11_HIGH_WIDE: &[(u32, u32)] = &[
    (0x16FE0, 0x16FE3), (0x17000, 0x187F7), (0x18800, 0x18AF2),
    (0x1B000, 0x1B11E), (0x1B150, 0x1B152), (0x1B164, 0x1B167),
    (0x1B170, 0x1B2FB), (0x1F004, 0x1F004), (0x1F0CF, 0x1F0CF),
    (0x1F18E, 0x1F18E), (0x1F191, 0x1F19A), (0x1F200, 0x1F202),
    (0x1F210, 0x1F23B), (0x1F240, 0x1F248), (0x1F250, 0x1F251),
    (0x1F260, 0x1F265), (0x1F300, 0x1F320), (0x1F32D, 0x1F335),
    (0x1F337, 0x1F37C), (0x1F37E, 0x1F393), (0x1F3A0, 0x1F3CA),
    (0x1F3CF, 0x1F3D3), (0x1F3E0, 0x1F3F0), (0x1F3F4, 0x1F3F4),
    (0x1F3F8, 0x1F43E), (0x1F440, 0x1F440), (0x1F442, 0x1F4FC),
    (0x1F4FF, 0x1F53D), (0x1F54B, 0x1F54E), (0x1F550, 0x1F567),
    (0x1F57A, 0x1F57A), (0x1F595, 0x1F596), (0x1F5A4, 0x1F5A4),
    (0x1F5FB, 0x1F64F), (0x1F680, 0x1F6C5), (0x1F6CC, 0x1F6CC),
    (0x1F6D0, 0x1F6D2), (0x1F6D5, 0x1F6D5), (0x1F6EB, 0x1F6EC),
    (0x1F6F4, 0x1F6FA), (0x1F7E0, 0x1F7EB), (0x1F90D, 0x1F971),
    (0x1F973, 0x1F976), (0x1F97A, 0x1F9A2), (0x1F9A5, 0x1F9AA),
    (0x1F9AE, 0x1F9CA), (0x1F9CD, 0x1F9FF), (0x1FA70, 0x1FA73),
    (0x1FA78, 0x1FA7A), (0x1FA80, 0x1FA82), (0x1FA90, 0x1FA95),
    (0x20000, 0x2FFFD), (0x30000, 0x3FFFD),
];


/// 글자 너비를 정하는 유니코드 방식. 기본(`V6`)은 xterm 헤드리스의 기본이고, 쓰다 만 글의 입력창 화면(`DraftScreen`)은 `V11`을 켠다
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Unicode {
    #[default]
    V6,
    V11,
}

fn bmp_table_v11() -> &'static [u8; 65536] {
    static TABLE: OnceLock<Box<[u8; 65536]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Box::new([1u8; 65536]);
        let fill = |table: &mut [u8; 65536], value: u8, from: usize, to: usize| {
            for cell in &mut table[from..to] {
                *cell = value;
            }
        };
        table[0] = 0;
        fill(&mut table, 0, 1, 32);
        fill(&mut table, 0, 0x7f, 0xa0);
        for (low, high) in V11_BMP_COMBINING {
            fill(&mut table, 0, *low as usize, *high as usize + 1);
        }
        for (low, high) in V11_BMP_WIDE {
            fill(&mut table, 2, *low as usize, *high as usize + 1);
        }
        table
    })
}

/// `UnicodeV11.wcwidth`
fn wcwidth_v11(code: u32) -> u8 {
    if code < 32 {
        return 0;
    }
    if code < 127 {
        return 1;
    }
    if code < 65536 {
        return bmp_table_v11()[code as usize];
    }
    if bisearch(code, V11_HIGH_COMBINING) {
        return 0;
    }
    if bisearch(code, V11_HIGH_WIDE) {
        return 2;
    }
    1
}

/// 한 코드 포인트의 너비(0·1·2). 시험이 xterm과 모든 코드 포인트를 견준다
pub fn unicode_width(code: u32, unicode: Unicode) -> u8 {
    match unicode {
        Unicode::V6 => wcwidth(code),
        Unicode::V11 => wcwidth_v11(code),
    }
}

fn bmp_table() -> &'static [u8; 65536] {
    static TABLE: OnceLock<Box<[u8; 65536]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Box::new([1u8; 65536]);
        let fill = |table: &mut [u8; 65536], value: u8, from: usize, to: usize| {
            for cell in &mut table[from..to] {
                *cell = value;
            }
        };
        table[0] = 0;
        fill(&mut table, 0, 1, 32);
        fill(&mut table, 0, 0x7f, 0xa0);
        fill(&mut table, 2, 0x1100, 0x1160);
        table[0x2329] = 2;
        table[0x232a] = 2;
        fill(&mut table, 2, 0x2e80, 0xa4d0);
        table[0x303f] = 1;
        fill(&mut table, 2, 0xac00, 0xd7a4);
        fill(&mut table, 2, 0xf900, 0xfb00);
        fill(&mut table, 2, 0xfe10, 0xfe1a);
        fill(&mut table, 2, 0xfe30, 0xfe70);
        fill(&mut table, 2, 0xff00, 0xff61);
        fill(&mut table, 2, 0xffe0, 0xffe7);
        for (low, high) in BMP_COMBINING {
            fill(&mut table, 0, *low as usize, *high as usize + 1);
        }
        table
    })
}

fn bisearch(code: u32, data: &[(u32, u32)]) -> bool {
    let (Some(first), Some(last)) = (data.first(), data.last()) else { return false };
    if code < first.0 || code > last.1 {
        return false;
    }
    data.binary_search_by(|(low, high)| {
        if code > *high {
            std::cmp::Ordering::Less
        } else if code < *low {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    })
    .is_ok()
}

/// `UnicodeV6.wcwidth`
fn wcwidth(code: u32) -> u8 {
    if code < 32 {
        return 0;
    }
    if code < 127 {
        return 1;
    }
    if code < 65536 {
        return bmp_table()[code as usize];
    }
    if bisearch(code, HIGH_COMBINING) {
        return 0;
    }
    if (0x20000..=0x2fffd).contains(&code) || (0x30000..=0x3fffd).contains(&code) {
        return 2;
    }
    1
}

/// `UnicodeV6.charProperties`(`(너비 << 1) | 붙임`). `preceding`은 앞 글자의 값(0이면 없음)
fn char_properties(code: u32, preceding: u32, unicode: Unicode) -> u32 {
    let mut width = u32::from(unicode_width(code, unicode));
    let mut should_join = width == 0 && preceding != 0;
    if should_join {
        let old_width = (preceding >> 1) & 3;
        if old_width == 0 {
            should_join = false;
        } else if old_width > width {
            width = old_width;
        }
    }
    (width << 1) | u32::from(should_join)
}

fn prop_width(value: u32) -> usize {
    ((value >> 1) & 3) as usize
}

// ───────────────────────── 칸과 줄 ─────────────────────────

/// 칸 하나. `cp == 0`이고 `combined`가 없으면 빈 칸이다. 넓은 글자의 둘째 칸은 너비 0의 빈 칸이다
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    cp: u32,
    combined: Option<String>,
    width: u8,
    /// 흐린 글(SGR 2)로 찍힌 칸. 쓰다 만 글의 입력창 읽기(`Screen::draft_lines`)만 본다. 지우기로 비운 칸은 늘 아니다(xterm의 지우기 속성은 흐림을 뺀다)
    dim: bool,
}

impl Cell {
    fn null() -> Self {
        Cell { cp: 0, combined: None, width: 1, dim: false }
    }

    fn has_content(&self) -> bool {
        self.cp != 0 || self.combined.is_some()
    }
}

#[derive(Clone, Debug)]
struct Line {
    cells: Vec<Cell>,
    wrapped: bool,
}

impl Line {
    fn blank(cols: usize, wrapped: bool) -> Self {
        Line { cells: vec![Cell::null(); cols], wrapped }
    }

    fn len(&self) -> usize {
        self.cells.len()
    }

    fn width_at(&self, index: usize) -> u8 {
        self.cells.get(index).map_or(0, |cell| cell.width)
    }

    fn has_content(&self, index: usize) -> bool {
        self.cells.get(index).is_some_and(Cell::has_content)
    }

    /// 칸 `index`를 코드 포인트·너비로 쓴다(범위 밖은 JS의 타입 배열처럼 무시한다)
    fn set_from_codepoint(&mut self, index: usize, cp: u32, width: u8) {
        if let Some(cell) = self.cells.get_mut(index) {
            *cell = Cell { cp, combined: None, width, dim: false };
        }
    }

    /// 출력으로 칸을 쓴다(현재 글꼴 속성의 흐림을 싣는다)
    fn set_printed(&mut self, index: usize, cp: u32, width: u8, dim: bool) {
        if let Some(cell) = self.cells.get_mut(index) {
            *cell = Cell { cp, combined: None, width, dim };
        }
    }

    fn set_cell(&mut self, index: usize, value: &Cell) {
        if let Some(cell) = self.cells.get_mut(index) {
            *cell = value.clone();
        }
    }

    fn add_codepoint(&mut self, index: usize, cp: u32, width: u8) {
        let Some(cell) = self.cells.get_mut(index) else { return };
        if let Some(combined) = cell.combined.as_mut() {
            if combined.chars().count() >= MAX_CELL_CODEPOINTS {
                return;
            }
            combined.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
        } else if cell.cp != 0 {
            let mut text = String::new();
            text.push(char::from_u32(cell.cp).unwrap_or('\u{fffd}'));
            text.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
            cell.combined = Some(text);
            cell.cp = 0;
        } else {
            cell.cp = cp;
            cell.width = 1;
        }
        if width != 0 {
            cell.width = width;
        }
    }

    fn insert_cells(&mut self, pos: usize, n: usize) {
        let length = self.len();
        if length == 0 {
            return;
        }
        let pos = pos % length;
        if pos > 0 && self.width_at(pos - 1) == 2 {
            self.set_from_codepoint(pos - 1, 0, 1);
        }
        if n < length - pos {
            for i in (0..length - pos - n).rev() {
                let value = self.cells[pos + i].clone();
                self.cells[pos + n + i] = value;
            }
            for i in 0..n {
                self.cells[pos + i] = Cell::null();
            }
        } else {
            for i in pos..length {
                self.cells[i] = Cell::null();
            }
        }
        if self.width_at(length - 1) == 2 {
            self.set_from_codepoint(length - 1, 0, 1);
        }
    }

    fn delete_cells(&mut self, pos: usize, n: usize) {
        let length = self.len();
        if length == 0 {
            return;
        }
        let pos = pos % length;
        if n < length - pos {
            for i in 0..length - pos - n {
                let value = self.cells[pos + n + i].clone();
                self.cells[pos + i] = value;
            }
            for i in length - n..length {
                self.cells[i] = Cell::null();
            }
        } else {
            for i in pos..length {
                self.cells[i] = Cell::null();
            }
        }
        if pos > 0 && self.width_at(pos - 1) == 2 {
            self.set_from_codepoint(pos - 1, 0, 1);
        }
        if self.width_at(pos) == 0 && !self.has_content(pos) {
            self.set_from_codepoint(pos, 0, 1);
        }
    }

    fn replace_cells(&mut self, start: usize, end: usize) {
        let length = self.len();
        if start > 0 && self.width_at(start - 1) == 2 {
            self.set_from_codepoint(start - 1, 0, 1);
        }
        if end < length && end > 0 && self.width_at(end - 1) == 2 {
            self.set_from_codepoint(end, 0, 1);
        }
        let mut at = start;
        while at < end && at < length {
            self.cells[at] = Cell::null();
            at += 1;
        }
    }

    fn resize(&mut self, cols: usize) {
        self.cells.resize(cols, Cell::null());
    }

    fn fill_null(&mut self) {
        for cell in &mut self.cells {
            *cell = Cell::null();
        }
    }

    /// 마지막 내용 칸까지의 길이(넓은 글자는 너비만큼)
    fn trimmed_length(&self) -> usize {
        for index in (0..self.cells.len()).rev() {
            let cell = &self.cells[index];
            if cell.has_content() {
                return index + usize::from(cell.width);
            }
        }
        0
    }

    fn copy_cells_from(&mut self, src: &Line, src_col: usize, dest_col: usize, length: usize, reverse: bool) {
        let mut copy = |cell: usize| {
            if let (Some(from), true) = (src.cells.get(src_col + cell), dest_col + cell < self.cells.len()) {
                self.cells[dest_col + cell] = from.clone();
            }
        };
        if reverse {
            for cell in (0..length).rev() {
                copy(cell);
            }
        } else {
            for cell in 0..length {
                copy(cell);
            }
        }
    }

    /// `translateToString(trimRight)`
    fn translate_to_string(&self, trim_right: bool) -> String {
        let mut end = self.len();
        if trim_right {
            end = end.min(self.trimmed_length());
        }
        let mut result = String::new();
        let mut at = 0usize;
        while at < end {
            let cell = &self.cells[at];
            if let Some(combined) = &cell.combined {
                result.push_str(combined);
            } else if cell.cp != 0 {
                result.push(char::from_u32(cell.cp).unwrap_or('\u{fffd}'));
            } else {
                result.push(' ');
            }
            at += usize::from(cell.width).max(1);
        }
        result
    }
}

// ───────────────────────── 버퍼(일반·대체) ─────────────────────────

struct Buf {
    lines: Vec<Line>,
    /// `lines.maxLength`
    max_len: usize,
    has_scrollback: bool,
    ybase: usize,
    x: usize,
    y: usize,
    scroll_top: usize,
    scroll_bottom: usize,
    tabs: HashSet<usize>,
    saved_x: usize,
    /// 절대 줄(`ybase + y`)
    saved_y: usize,
    saved_charset: Charset,
    /// DECSC가 저장한 흐림 속성(xterm의 `savedCurAttrData`)
    saved_dim: bool,
    cols: usize,
    rows: usize,
    scrollback: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Charset {
    Default,
    /// DEC 특수 문자·선 그리기(`0`)
    Dec,
    /// 영국(`A`)
    Uk,
}

impl Buf {
    fn new(cols: usize, rows: usize, has_scrollback: bool, scrollback: usize) -> Self {
        let mut buf = Buf {
            lines: Vec::new(),
            max_len: 0,
            has_scrollback,
            ybase: 0,
            x: 0,
            y: 0,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            tabs: HashSet::new(),
            saved_x: 0,
            saved_y: 0,
            saved_charset: Charset::Default,
            saved_dim: false,
            cols,
            rows,
            scrollback,
        };
        buf.max_len = buf.correct_len(rows);
        buf.setup_tab_stops(None);
        buf
    }

    fn correct_len(&self, rows: usize) -> usize {
        if self.has_scrollback {
            rows + self.scrollback
        } else {
            rows
        }
    }

    fn fill_viewport_rows(&mut self) {
        if self.lines.is_empty() {
            for _ in 0..self.rows {
                self.lines.push(Line::blank(self.cols, false));
            }
        }
    }

    fn clear(&mut self) {
        self.ybase = 0;
        self.y = 0;
        self.x = 0;
        self.lines = Vec::new();
        self.max_len = self.correct_len(self.rows);
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.setup_tab_stops(None);
    }

    fn prev_stop(&self, x: usize) -> usize {
        // `while (!tabs[--x] && x > 0);`
        let mut x = x as i64;
        loop {
            x -= 1;
            if x >= 0 && self.tabs.contains(&(x as usize)) {
                break;
            }
            if x <= 0 {
                break;
            }
        }
        if x >= self.cols as i64 {
            self.cols - 1
        } else if x < 0 {
            0
        } else {
            x as usize
        }
    }

    fn next_stop(&self, x: usize) -> usize {
        let mut x = x;
        loop {
            x += 1;
            if self.tabs.contains(&x) || x >= self.cols {
                break;
            }
        }
        if x >= self.cols {
            self.cols - 1
        } else {
            x
        }
    }

    fn setup_tab_stops(&mut self, from: Option<usize>) {
        let mut at = match from {
            Some(index) => {
                if self.tabs.contains(&index) {
                    index
                } else {
                    self.prev_stop(index)
                }
            }
            None => {
                self.tabs.clear();
                0
            }
        };
        while at < self.cols {
            self.tabs.insert(at);
            at += TAB_WIDTH;
        }
    }

    fn is_full(&self) -> bool {
        self.lines.len() == self.max_len
    }

    /// `Buffer.resize`(+ 줄 합치기). `new_cols`·`new_rows`는 이미 최솟값 이상이다
    fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_max = self.correct_len(new_rows);
        if new_max > self.max_len {
            self.max_len = new_max;
        }
        if !self.lines.is_empty() {
            if self.cols < new_cols {
                for line in &mut self.lines {
                    line.resize(new_cols);
                }
            }
            let mut add_to_y = 0usize;
            if self.rows < new_rows {
                for _ in self.rows..new_rows {
                    if self.lines.len() < new_rows + self.ybase {
                        if self.ybase > 0 && self.lines.len() <= self.ybase + self.y + add_to_y + 1 {
                            self.ybase -= 1;
                            add_to_y += 1;
                        } else {
                            self.lines.push(Line::blank(new_cols, false));
                        }
                    }
                }
            } else {
                for _ in new_rows..self.rows {
                    if self.lines.len() > new_rows + self.ybase {
                        if self.lines.len() > self.ybase + self.y + 1 {
                            self.lines.pop();
                        } else {
                            self.ybase += 1;
                        }
                    }
                }
            }
            if new_max < self.max_len {
                let to_trim = self.lines.len().saturating_sub(new_max);
                if to_trim > 0 {
                    self.lines.drain(0..to_trim);
                    self.ybase = self.ybase.saturating_sub(to_trim);
                    self.saved_y = self.saved_y.saturating_sub(to_trim);
                }
                self.max_len = new_max;
            }
            self.x = self.x.min(new_cols - 1);
            self.y = self.y.min(new_rows - 1);
            self.y += add_to_y;
            self.saved_x = self.saved_x.min(new_cols - 1);
            self.scroll_top = 0;
        }
        self.scroll_bottom = new_rows - 1;
        if self.has_scrollback {
            self.reflow(new_cols, new_rows);
            if self.cols > new_cols {
                for line in &mut self.lines {
                    line.resize(new_cols);
                }
            }
        }
        self.cols = new_cols;
        self.rows = new_rows;
    }

    fn reflow(&mut self, new_cols: usize, new_rows: usize) {
        if self.cols == new_cols {
            return;
        }
        if new_cols > self.cols {
            self.reflow_larger(new_cols, new_rows);
        } else {
            self.reflow_smaller(new_cols, new_rows);
        }
    }

    fn reflow_larger(&mut self, new_cols: usize, new_rows: usize) {
        let to_remove = reflow_larger_lines_to_remove(&mut self.lines, self.cols, new_cols, self.ybase + self.y);
        if to_remove.is_empty() {
            return;
        }
        // 새 배치: 지울 줄을 뺀 줄들
        let mut keep: Vec<bool> = vec![true; self.lines.len()];
        let mut count_removed = 0usize;
        for pair in to_remove.chunks(2) {
            let (start, count) = (pair[0], pair[1]);
            for flag in keep.iter_mut().skip(start).take(count) {
                *flag = false;
            }
            count_removed += count;
        }
        let mut index = 0usize;
        self.lines.retain(|_| {
            let keep_it = keep[index];
            index += 1;
            keep_it
        });
        // 보이는 영역 맞추기
        let mut adjustments = count_removed;
        while adjustments > 0 {
            adjustments -= 1;
            if self.ybase == 0 {
                if self.y > 0 {
                    self.y -= 1;
                }
                if self.lines.len() < new_rows {
                    self.lines.push(Line::blank(new_cols, false));
                }
            } else {
                self.ybase -= 1;
            }
        }
        self.saved_y = self.saved_y.saturating_sub(count_removed);
    }

    fn reflow_smaller(&mut self, new_cols: usize, new_rows: usize) {
        let old_cols = self.cols;
        let mut to_insert: Vec<(usize, Vec<Line>)> = Vec::new();
        let mut count_to_insert = 0usize;
        let mut y = self.lines.len() as i64 - 1;
        while y >= 0 {
            let mut yy = y as usize;
            // 줄이 줄어 이 번호가 이미 없으면 건너뛴다(xterm의 `lines.get(y)`가 없음을 돌려주는 자리)
            let Some(next) = self.lines.get(yy) else {
                y -= 1;
                continue;
            };
            if !next.wrapped && next.trimmed_length() <= new_cols {
                y -= 1;
                continue;
            }
            // 이어진 줄 모으기: 시작 줄까지 올라간다
            let mut start = yy;
            while self.lines[start].wrapped && start > 0 {
                start -= 1;
            }
            yy = start;
            let end = (y as usize + 1).min(self.lines.len());
            let mut wrapped: Vec<Line> = self.lines[yy..end].to_vec();
            // 커서가 든 줄은 건드리지 않는다(`reflowCursorLine` 기본값 false)
            let absolute_y = self.ybase + self.y;
            if absolute_y >= yy && absolute_y < yy + wrapped.len() {
                y = yy as i64 - 1;
                continue;
            }
            let last_line_length = wrapped.last().map_or(0, Line::trimmed_length);
            let dest_lengths = reflow_smaller_new_line_lengths(&wrapped, old_cols, new_cols);
            let lines_to_add = dest_lengths.len() as i64 - wrapped.len() as i64;
            let lines_to_add_n = lines_to_add.max(0) as usize;
            let trimmed_lines: i64 = if self.ybase == 0 && self.y != self.lines.len() - 1 {
                (self.y as i64 - self.max_len as i64 + lines_to_add).max(0)
            } else {
                (self.lines.len() as i64 - self.max_len as i64 + lines_to_add).max(0)
            };
            let original_len = wrapped.len();
            let mut new_lines: Vec<Line> = Vec::new();
            for _ in 0..lines_to_add_n {
                new_lines.push(Line::blank(new_cols, true));
            }
            wrapped.extend(new_lines.iter().cloned());
            // 셀을 뒤에서부터 새 자리로 옮긴다
            let mut dest_index = dest_lengths.len() as i64 - 1;
            let mut dest_col = dest_lengths[dest_index as usize];
            if dest_col == 0 {
                dest_index -= 1;
                dest_col = dest_lengths.get(dest_index.max(0) as usize).copied().unwrap_or(0);
            }
            let mut src_index = wrapped.len() as i64 - lines_to_add_n as i64 - 1;
            let mut src_col = last_line_length;
            while src_index >= 0 {
                let cells_to_copy = src_col.min(dest_col);
                if dest_index < 0 || dest_index as usize >= wrapped.len() {
                    break;
                }
                let source = wrapped[src_index as usize].clone();
                wrapped[dest_index as usize].copy_cells_from(&source, src_col - cells_to_copy, dest_col - cells_to_copy, cells_to_copy, true);
                dest_col -= cells_to_copy;
                if dest_col == 0 {
                    dest_index -= 1;
                    dest_col = dest_lengths.get(dest_index.max(0) as usize).copied().unwrap_or(0);
                }
                src_col -= cells_to_copy;
                if src_col == 0 {
                    src_index -= 1;
                    let at = src_index.max(0) as usize;
                    src_col = wrapped_line_trimmed_length(&wrapped, at, old_cols);
                }
            }
            // 넓은 글자가 다음 줄로 넘어갔으면 줄 끝을 비운다
            for (i, length) in dest_lengths.iter().enumerate() {
                if i < wrapped.len() && *length < new_cols {
                    wrapped[i].set_cell(*length, &Cell::null());
                }
            }
            // 원래 자리에 되돌린다(새 줄은 따로 모아 뒤에 끼운다)
            for (offset, line) in wrapped.iter().take(original_len).enumerate() {
                self.lines[yy + offset] = line.clone();
            }
            let inserted: Vec<Line> = wrapped.iter().skip(original_len).cloned().collect();
            if !inserted.is_empty() {
                count_to_insert += inserted.len();
                to_insert.push((yy + original_len, inserted));
            }
            // 보이는 영역 맞추기
            let mut adjustments = lines_to_add - trimmed_lines;
            while adjustments > 0 {
                adjustments -= 1;
                if self.ybase == 0 {
                    if self.y < new_rows - 1 {
                        self.y += 1;
                        self.lines.pop();
                    } else {
                        self.ybase += 1;
                    }
                } else if self.ybase < self.max_len.min(self.lines.len() + count_to_insert) - new_rows {
                    self.ybase += 1;
                }
            }
            self.saved_y = (self.saved_y as i64 + lines_to_add).min((self.ybase + new_rows - 1) as i64).max(0) as usize;
            y = yy as i64 - 1;
        }
        if !to_insert.is_empty() {
            // 원래 줄들 사이에 새 줄을 끼운다(원래 줄 번호는 줄이기 전 기준이다). 맨 앞에서 넘치는 줄은 버린다
            to_insert.sort_by_key(|(at, _)| *at);
            let originals = std::mem::take(&mut self.lines);
            let mut merged: Vec<Line> = Vec::with_capacity(originals.len() + count_to_insert);
            let mut pending = to_insert.into_iter().peekable();
            for (index, line) in originals.into_iter().enumerate() {
                while let Some((at, _)) = pending.peek() {
                    if *at == index {
                        let (_, lines) = pending.next().expect("peek 뒤");
                        merged.extend(lines);
                    } else {
                        break;
                    }
                }
                merged.push(line);
            }
            for (_, lines) in pending {
                merged.extend(lines);
            }
            if merged.len() > self.max_len {
                let drop = merged.len() - self.max_len;
                merged.drain(0..drop);
            }
            self.lines = merged;
        }
    }
}

fn wrapped_line_trimmed_length(lines: &[Line], i: usize, cols: usize) -> usize {
    if i == lines.len() - 1 {
        return lines[i].trimmed_length();
    }
    let ends_in_null = !lines[i].has_content(cols - 1) && lines[i].width_at(cols - 1) == 1;
    let following_starts_wide = lines[i + 1].width_at(0) == 2;
    if ends_in_null && following_starts_wide {
        return cols - 1;
    }
    cols
}

fn reflow_smaller_new_line_lengths(wrapped: &[Line], old_cols: usize, new_cols: usize) -> Vec<usize> {
    let mut lengths = Vec::new();
    let cells_needed: usize = (0..wrapped.len()).map(|i| wrapped_line_trimmed_length(wrapped, i, old_cols)).sum();
    let mut src_col = 0usize;
    let mut src_line = 0usize;
    let mut cells_available = 0usize;
    while cells_available < cells_needed {
        if cells_needed - cells_available < new_cols {
            lengths.push(cells_needed - cells_available);
            break;
        }
        src_col += new_cols;
        let old_trimmed = wrapped_line_trimmed_length(wrapped, src_line, old_cols);
        if src_col > old_trimmed {
            src_col -= old_trimmed;
            src_line += 1;
        }
        let ends_with_wide = src_col > 0 && wrapped.get(src_line).is_some_and(|line| line.width_at(src_col - 1) == 2);
        if ends_with_wide {
            src_col -= 1;
        }
        let length = if ends_with_wide { new_cols - 1 } else { new_cols };
        lengths.push(length);
        cells_available += length;
    }
    lengths
}

/// `reflowLargerGetLinesToRemove`: 합칠 수 있는 줄을 앞 줄로 당기고, 지울 줄을 `[시작, 개수, 시작, 개수 …]`로 돌려준다
fn reflow_larger_lines_to_remove(lines: &mut [Line], old_cols: usize, new_cols: usize, absolute_y: usize) -> Vec<usize> {
    let mut to_remove = Vec::new();
    let mut y = 0usize;
    while y + 1 < lines.len() {
        let mut i = y + 1;
        if !lines[i].wrapped {
            y += 1;
            continue;
        }
        let mut group_end = y; // 마지막 줄 번호(포함)
        let mut next = i;
        while next < lines.len() && lines[next].wrapped {
            group_end = next;
            next += 1;
        }
        i = next;
        let len = group_end - y + 1;
        // 커서가 든 줄은 건드리지 않는다
        if absolute_y >= y && absolute_y < i {
            y += len;
            continue;
        }
        let mut wrapped: Vec<Line> = lines[y..y + len].to_vec();
        let mut dest_index = 0usize;
        let mut dest_col = wrapped_line_trimmed_length(&wrapped, dest_index, old_cols);
        let mut src_index = 1usize;
        let mut src_col = 0usize;
        while src_index < wrapped.len() {
            let src_trimmed = wrapped_line_trimmed_length(&wrapped, src_index, old_cols);
            let src_remaining = src_trimmed - src_col;
            let dest_remaining = new_cols - dest_col;
            let cells_to_copy = src_remaining.min(dest_remaining);
            let source = wrapped[src_index].clone();
            wrapped[dest_index].copy_cells_from(&source, src_col, dest_col, cells_to_copy, false);
            dest_col += cells_to_copy;
            if dest_col == new_cols {
                dest_index += 1;
                dest_col = 0;
            }
            src_col += cells_to_copy;
            if src_col == src_trimmed {
                src_index += 1;
                src_col = 0;
            }
            if dest_col == 0 && dest_index != 0 && wrapped[dest_index - 1].width_at(new_cols - 1) == 2 {
                let previous = wrapped[dest_index - 1].clone();
                wrapped[dest_index].copy_cells_from(&previous, new_cols - 1, dest_col, 1, false);
                dest_col += 1;
                wrapped[dest_index - 1].set_cell(new_cols - 1, &Cell::null());
            }
        }
        // 남은 칸을 비운다
        wrapped[dest_index].replace_cells(dest_col, new_cols);
        let mut count_to_remove = 0usize;
        for k in (1..wrapped.len()).rev() {
            if k > dest_index || wrapped[k].trimmed_length() == 0 {
                count_to_remove += 1;
            } else {
                break;
            }
        }
        for (offset, line) in wrapped.iter().enumerate() {
            lines[y + offset] = line.clone();
        }
        if count_to_remove > 0 {
            to_remove.push(y + wrapped.len() - count_to_remove);
            to_remove.push(count_to_remove);
        }
        y += len;
    }
    to_remove
}

// ───────────────────────── 글 해석 상태 ─────────────────────────

/// xterm.js의 `Utf8ToUtf32`를 그대로 옮긴 것: 잘못된 바이트열은 조용히 버리고(U+FFFD로 바꾸지 않는다) U+FEFF도 버린다. 덩어리 끝에 잘린 글자는 `interim`에 두었다가 다음 덩어리에서 잇는다.
/// **xterm의 잇기에는 잘못이 있고 그대로 옮겼다**: 잘린 글자의 둘째 바이트가 `0x80`·`0xC0`처럼 아래 여섯 비트가 0이면(예: `U+200B`의 `E2 80 8B`) 거기서 읽기를 멈춰 글자가 사라지거나 바뀐다
#[derive(Default)]
struct Utf8Decoder {
    interim: [u8; 4],
}

impl Utf8Decoder {
    fn decode(&mut self, input: &[u8]) -> Vec<u32> {
        let length = input.len();
        let mut out = Vec::with_capacity(length);
        if length == 0 {
            return out;
        }
        let mut start_pos = 0usize;
        if self.interim[0] != 0 {
            let mut discard = false;
            let lead = u32::from(self.interim[0]);
            let mut cp = lead & if lead & 0xE0 == 0xC0 { 0x1F } else if lead & 0xF0 == 0xE0 { 0x0F } else { 0x07 };
            let mut pos = 0usize;
            loop {
                pos += 1;
                let tmp = if pos < 4 { u32::from(self.interim[pos]) & 0x3F } else { 0 };
                if tmp == 0 || pos >= 4 {
                    break;
                }
                cp = (cp << 6) | tmp;
            }
            let kind = if self.interim[0] & 0xE0 == 0xC0 { 2 } else if self.interim[0] & 0xF0 == 0xE0 { 3 } else { 4 };
            let missing = kind - pos as i64;
            while (start_pos as i64) < missing {
                if start_pos >= length {
                    return out;
                }
                let tmp = input[start_pos];
                start_pos += 1;
                if tmp & 0xC0 != 0x80 {
                    start_pos -= 1;
                    discard = true;
                    break;
                }
                if pos < 3 {
                    self.interim[pos] = tmp;
                }
                pos += 1;
                cp = (cp << 6) | u32::from(tmp & 0x3F);
            }
            if !discard {
                match kind {
                    2 => {
                        if cp < 0x80 {
                            start_pos = start_pos.saturating_sub(1);
                        } else {
                            out.push(cp);
                        }
                    }
                    3 => {
                        if !(cp < 0x0800 || (0xD800..=0xDFFF).contains(&cp) || cp == 0xFEFF) {
                            out.push(cp);
                        }
                    }
                    _ => {
                        if !(cp < 0x10000 || cp > 0x10FFFF) {
                            out.push(cp);
                        }
                    }
                }
            }
            self.interim = [0; 4];
        }
        let mut i = start_pos;
        while i < length {
            let byte1 = input[i];
            i += 1;
            if byte1 < 0x80 {
                out.push(u32::from(byte1));
            } else if byte1 & 0xE0 == 0xC0 {
                if i >= length {
                    self.interim[0] = byte1;
                    return out;
                }
                let byte2 = input[i];
                i += 1;
                if byte2 & 0xC0 != 0x80 {
                    i -= 1;
                    continue;
                }
                let cp = u32::from(byte1 & 0x1F) << 6 | u32::from(byte2 & 0x3F);
                if cp < 0x80 {
                    i -= 1;
                    continue;
                }
                out.push(cp);
            } else if byte1 & 0xF0 == 0xE0 {
                if i >= length {
                    self.interim[0] = byte1;
                    return out;
                }
                let byte2 = input[i];
                i += 1;
                if byte2 & 0xC0 != 0x80 {
                    i -= 1;
                    continue;
                }
                if i >= length {
                    self.interim[0] = byte1;
                    self.interim[1] = byte2;
                    return out;
                }
                let byte3 = input[i];
                i += 1;
                if byte3 & 0xC0 != 0x80 {
                    i -= 1;
                    continue;
                }
                let cp = u32::from(byte1 & 0x0F) << 12 | u32::from(byte2 & 0x3F) << 6 | u32::from(byte3 & 0x3F);
                if cp < 0x0800 || (0xD800..=0xDFFF).contains(&cp) || cp == 0xFEFF {
                    continue;
                }
                out.push(cp);
            } else if byte1 & 0xF8 == 0xF0 {
                if i >= length {
                    self.interim[0] = byte1;
                    return out;
                }
                let byte2 = input[i];
                i += 1;
                if byte2 & 0xC0 != 0x80 {
                    i -= 1;
                    continue;
                }
                if i >= length {
                    self.interim[0] = byte1;
                    self.interim[1] = byte2;
                    return out;
                }
                let byte3 = input[i];
                i += 1;
                if byte3 & 0xC0 != 0x80 {
                    i -= 1;
                    continue;
                }
                if i >= length {
                    self.interim[0] = byte1;
                    self.interim[1] = byte2;
                    self.interim[2] = byte3;
                    return out;
                }
                let byte4 = input[i];
                i += 1;
                if byte4 & 0xC0 != 0x80 {
                    i -= 1;
                    continue;
                }
                let cp = u32::from(byte1 & 0x07) << 18 | u32::from(byte2 & 0x3F) << 12 | u32::from(byte3 & 0x3F) << 6 | u32::from(byte4 & 0x3F);
                if !(0x10000..=0x10FFFF).contains(&cp) {
                    continue;
                }
                out.push(cp);
            }
            // 그 밖의 바이트(홀로 선 이어짐 바이트·0xF8 이상)는 버린다
        }
        out
    }
}

struct Term {
    cols: usize,
    rows: usize,
    scrollback: usize,
    normal: Buf,
    alt: Buf,
    alt_active: bool,
    wraparound: bool,
    origin: bool,
    insert_mode: bool,
    reverse_wraparound: bool,
    convert_eol: bool,
    charset: Charset,
    charsets: [Charset; 4],
    glevel: usize,
    preceding_join: u32,
    /// 지금 모으는 출력 덩어리(xterm의 `print(data, start, end)` 한 번)
    run: Vec<u32>,
    /// 글자 너비 방식
    unicode: Unicode,
    /// 지금 글꼴 속성이 흐림(SGR 2)인가
    cur_dim: bool,
    /// 괄호 붙여 넣기 모드(DECSET 2004). CLI가 붙여 넣기를 받는 상태인지 본다
    bracketed_paste: bool,
}

const GLEVEL_OF: [(u8, usize); 6] = [(b'(', 0), (b')', 1), (b'*', 2), (b'+', 3), (b'-', 1), (b'.', 2)];

impl Term {
    fn new(cols: usize, rows: usize, scrollback: usize, unicode: Unicode) -> Self {
        let mut normal = Buf::new(cols, rows, true, scrollback);
        normal.fill_viewport_rows();
        let alt = Buf::new(cols, rows, false, scrollback);
        Term {
            cols,
            rows,
            scrollback,
            normal,
            alt,
            alt_active: false,
            wraparound: true,
            origin: false,
            insert_mode: false,
            reverse_wraparound: false,
            convert_eol: false,
            charset: Charset::Default,
            charsets: [Charset::Default; 4],
            glevel: 0,
            preceding_join: 0,
            run: Vec::new(),
            unicode,
            cur_dim: false,
            bracketed_paste: false,
        }
    }

    fn b(&mut self) -> &mut Buf {
        if self.alt_active {
            &mut self.alt
        } else {
            &mut self.normal
        }
    }

    fn bi(&self) -> &Buf {
        if self.alt_active {
            &self.alt
        } else {
            &self.normal
        }
    }

    fn line_mut(&mut self, y: usize) -> Option<&mut Line> {
        let buf = self.b();
        let at = buf.ybase + y;
        buf.lines.get_mut(at)
    }

    // ── 크기 ──

    fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(MIN_COLS), rows.max(MIN_ROWS));
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.flush_run();
        self.cols = cols;
        self.rows = rows;
        self.normal.resize(cols, rows);
        self.alt.resize(cols, rows);
        self.normal.setup_tab_stops(Some(cols));
        self.alt.setup_tab_stops(Some(cols));
    }

    fn full_reset(&mut self) {
        let (cols, rows, scrollback, unicode) = (self.cols, self.rows, self.scrollback, self.unicode);
        *self = Term::new(cols, rows, scrollback, unicode);
    }

    // ── 스크롤 ──

    /// `BufferService.scroll`. 활성 버퍼에서 맨 아래 줄 한 줄을 올린다. 올리기 전의 맨 아래 줄이 한 칸 위로 밀렸는가를 돌려준다
    fn scroll(&mut self, is_wrapped: bool) -> bool {
        let cols = self.cols;
        let buf = self.b();
        let new_line = Line::blank(cols, is_wrapped);
        let top_row = buf.ybase + buf.scroll_top;
        let bottom_row = buf.ybase + buf.scroll_bottom;
        if buf.scroll_top == 0 {
            let will_trim = buf.is_full();
            let mut shifted = false;
            if bottom_row == buf.lines.len() - 1 {
                if will_trim {
                    buf.lines.remove(0);
                    shifted = true;
                }
                buf.lines.push(new_line);
            } else {
                // xterm의 `splice`는 끝을 넘은 자리에도 던지지 않는다(구멍이 생긴다). 이 쪽은 구멍을 두지 않고 끝에 붙인다
                buf.lines.insert((bottom_row + 1).min(buf.lines.len()), new_line);
                if buf.lines.len() > buf.max_len {
                    buf.lines.remove(0);
                    shifted = true;
                }
            }
            if !will_trim {
                buf.ybase += 1;
            }
            shifted
        } else {
            let height = bottom_row - top_row + 1;
            if height > 1 {
                buf.lines.remove(top_row);
                buf.lines.insert(bottom_row, new_line);
            } else {
                buf.lines[bottom_row] = new_line;
            }
            true
        }
    }

    // ── 출력 ──

    fn flush_run(&mut self) {
        if self.run.is_empty() {
            return;
        }
        let run = std::mem::take(&mut self.run);
        self.print_run(&run);
    }

    /// xterm `InputHandler.print`
    fn print_run(&mut self, data: &[u32]) {
        let (cols, dim) = (self.cols, self.cur_dim);
        let wraparound = self.wraparound;
        let insert_mode = self.insert_mode;
        {
            let buf = self.b();
            let (x, row_at) = (buf.x, buf.ybase + buf.y);
            if x > 0 && !data.is_empty() && buf.lines.get(row_at).is_some_and(|line| line.width_at(x - 1) == 2) {
                buf.lines[row_at].set_from_codepoint(x - 1, 0, 1);
            }
        }
        let mut preceding = self.preceding_join;
        for &raw in data {
            let mut code = raw;
            if code < 127 {
                let mapped = match self.charset {
                    Charset::Dec => dec_special(code),
                    Charset::Uk => (code == u32::from(b'#')).then_some(0xa3),
                    Charset::Default => None,
                };
                if let Some(mapped) = mapped {
                    code = mapped;
                }
            }
            let current = char_properties(code, preceding, self.unicode);
            let mut width = prop_width(current);
            let should_join = current & 1 != 0;
            let old_width = if should_join { prop_width(preceding) } else { 0 };
            preceding = current;

            let x_now = self.bi().x;
            if x_now + width - old_width > cols {
                if wraparound {
                    let (old_col, row_before) = {
                        let buf = self.b();
                        let old_col = buf.x - old_width;
                        buf.x = old_width;
                        buf.y += 1;
                        (old_col, buf.ybase + buf.y - 1)
                    };
                    let mut old_abs = row_before;
                    let scroll_bottom = self.bi().scroll_bottom;
                    if self.bi().y == scroll_bottom + 1 {
                        self.b().y -= 1;
                        if self.scroll(true) {
                            old_abs = old_abs.saturating_sub(1);
                        }
                    } else {
                        let rows = self.rows;
                        let buf = self.b();
                        if buf.y >= rows {
                            buf.y = rows - 1;
                        }
                        let at = buf.ybase + buf.y;
                        if let Some(line) = buf.lines.get_mut(at) {
                            line.wrapped = true;
                        }
                    }
                    let buf = self.b();
                    let new_abs = buf.ybase + buf.y;
                    if old_width > 0 && new_abs < buf.lines.len() && old_abs < buf.lines.len() {
                        let source = buf.lines[old_abs].clone();
                        buf.lines[new_abs].copy_cells_from(&source, old_col, 0, old_width, false);
                    }
                    let mut at = old_col;
                    while at < cols {
                        if let Some(line) = buf.lines.get_mut(old_abs) {
                            line.set_from_codepoint(at, 0, 1);
                        }
                        at += 1;
                    }
                } else {
                    self.b().x = cols - 1;
                    if width == 2 {
                        continue;
                    }
                }
            }

            let (x, row_at) = {
                let buf = self.b();
                (buf.x, buf.ybase + buf.y)
            };
            if should_join && x > 0 {
                let Some(line) = self.b().lines.get_mut(row_at) else { continue };
                let offset = if line.width_at(x - 1) != 0 { 1 } else { 2 };
                line.add_codepoint(x.saturating_sub(offset), code, width as u8);
                let mut delta = width as i64 - old_width as i64;
                let mut at = x;
                while delta > 0 {
                    delta -= 1;
                    line.set_from_codepoint(at, 0, 0);
                    at += 1;
                }
                self.b().x = at;
                continue;
            }
            if insert_mode {
                if let Some(line) = self.b().lines.get_mut(row_at) {
                    line.insert_cells(x, width - old_width);
                    if line.width_at(cols - 1) == 2 {
                        line.set_from_codepoint(cols - 1, 0, 1);
                    }
                }
            }
            let mut at = x;
            if let Some(line) = self.b().lines.get_mut(row_at) {
                line.set_printed(at, code, width as u8, dim);
                at += 1;
                if width > 0 {
                    width -= 1;
                    while width > 0 {
                        line.set_from_codepoint(at, 0, 0);
                        at += 1;
                        width -= 1;
                    }
                }
            } else {
                at += 1;
            }
            self.b().x = at;
        }
        self.preceding_join = preceding;
        let buf = self.b();
        let (x, row_at) = (buf.x, buf.ybase + buf.y);
        if x < cols && !data.is_empty() {
            if let Some(line) = buf.lines.get_mut(row_at) {
                if line.width_at(x) == 0 && !line.has_content(x) {
                    line.set_from_codepoint(x, 0, 1);
                }
            }
        }
    }

    // ── 제어 문자 ──

    fn line_feed(&mut self) {
        if self.convert_eol {
            self.b().x = 0;
        }
        let rows = self.rows;
        self.b().y += 1;
        let (y, scroll_bottom) = {
            let buf = self.bi();
            (buf.y, buf.scroll_bottom)
        };
        if y == scroll_bottom + 1 {
            self.b().y -= 1;
            self.scroll(false);
        } else if y >= rows {
            self.b().y = rows - 1;
        } else if let Some(line) = self.line_mut(y) {
            line.wrapped = false;
        }
        let cols = self.cols;
        if self.bi().x >= cols {
            self.b().x -= 1;
        }
    }

    fn backspace(&mut self) {
        if !self.reverse_wraparound {
            self.restrict_cursor(None);
            if self.bi().x > 0 {
                self.b().x -= 1;
            }
            return;
        }
        self.restrict_cursor(Some(self.cols));
        if self.bi().x > 0 {
            self.b().x -= 1;
        } else {
            let (x, y, top, bottom) = {
                let buf = self.bi();
                (buf.x, buf.y, buf.scroll_top, buf.scroll_bottom)
            };
            let wrapped = {
                let buf = self.bi();
                buf.lines.get(buf.ybase + y).is_some_and(|line| line.wrapped)
            };
            if x == 0 && y > top && y <= bottom && wrapped {
                if let Some(line) = self.line_mut(y) {
                    line.wrapped = false;
                }
                let cols = self.cols;
                self.b().y -= 1;
                self.b().x = cols - 1;
                let (x, y) = (self.bi().x, self.bi().y);
                let tail_blank = self.bi().lines.get(self.bi().ybase + y).is_some_and(|line| line.width_at(x) != 0 && !line.has_content(x));
                if tail_blank {
                    self.b().x -= 1;
                }
            }
        }
        self.restrict_cursor(None);
    }

    fn tab(&mut self) {
        let cols = self.cols;
        if self.bi().x >= cols {
            return;
        }
        let x = self.bi().x;
        let next = self.bi().next_stop(x);
        self.b().x = next;
    }

    fn restrict_cursor(&mut self, max_col: Option<usize>) {
        let (cols, rows, origin) = (self.cols, self.rows, self.origin);
        let max_col = max_col.unwrap_or(cols - 1);
        let buf = self.b();
        buf.x = buf.x.min(max_col);
        buf.y = if origin { buf.y.clamp(buf.scroll_top, buf.scroll_bottom) } else { buf.y.min(rows - 1) };
    }

    fn set_cursor(&mut self, x: i64, y: i64) {
        let origin = self.origin;
        let buf = self.b();
        buf.x = x.max(0) as usize;
        buf.y = if origin { (buf.scroll_top as i64 + y).max(0) as usize } else { y.max(0) as usize };
        self.restrict_cursor(None);
    }

    fn move_cursor(&mut self, dx: i64, dy: i64) {
        self.restrict_cursor(None);
        let (x, y) = (self.bi().x as i64, self.bi().y as i64);
        self.set_cursor(x + dx, y + dy);
    }

    fn cursor_up(&mut self, n: i64) {
        let diff = self.bi().y as i64 - self.bi().scroll_top as i64;
        if diff >= 0 {
            self.move_cursor(0, -diff.min(n));
        } else {
            self.move_cursor(0, -n);
        }
    }

    fn cursor_down(&mut self, n: i64) {
        let diff = self.bi().scroll_bottom as i64 - self.bi().y as i64;
        if diff >= 0 {
            self.move_cursor(0, diff.min(n));
        } else {
            self.move_cursor(0, n);
        }
    }

    fn index(&mut self) {
        self.restrict_cursor(None);
        let rows = self.rows;
        self.b().y += 1;
        let (y, bottom) = (self.bi().y, self.bi().scroll_bottom);
        if y == bottom + 1 {
            self.b().y -= 1;
            self.scroll(false);
        } else if y >= rows {
            self.b().y = rows - 1;
        }
        self.restrict_cursor(None);
    }

    fn reverse_index(&mut self) {
        self.restrict_cursor(None);
        let (y, top, bottom, ybase) = {
            let buf = self.bi();
            (buf.y, buf.scroll_top, buf.scroll_bottom, buf.ybase)
        };
        if y == top {
            let cols = self.cols;
            let buf = self.b();
            // `shiftElements(ybase + y, 영역 높이, 1)` 뒤 맨 위에 빈 줄: 영역의 맨 아래 줄을 버리고 맨 위에 빈 줄을 끼운 것과 같다
            let (start, bottom_abs) = (ybase + y, ybase + bottom);
            if bottom_abs < buf.lines.len() {
                buf.lines.remove(bottom_abs);
            }
            buf.lines.insert(start.min(buf.lines.len()), Line::blank(cols, false));
        } else {
            // 영역 위에 있으면 0 아래로 내려가지 않는다(xterm은 -1로 만든 뒤 `_restrictCursor`가 0으로 올린다)
            let buf = self.b();
            buf.y = buf.y.saturating_sub(1);
            self.restrict_cursor(None);
        }
    }

    // ── 지우기 ──

    fn erase_in_buffer_line(&mut self, y: usize, start: usize, end: usize, clear_wrap: bool) {
        if let Some(line) = self.line_mut(y) {
            line.replace_cells(start, end);
            if clear_wrap {
                line.wrapped = false;
            }
        }
    }

    fn reset_buffer_line(&mut self, y: usize) {
        if let Some(line) = self.line_mut(y) {
            line.fill_null();
            line.wrapped = false;
        }
    }

    fn erase_in_display(&mut self, mode: i64) {
        let cols = self.cols;
        self.restrict_cursor(Some(cols));
        let rows = self.rows;
        let (x, y) = (self.bi().x, self.bi().y);
        match mode {
            0 => {
                self.erase_in_buffer_line(y, x, cols, x == 0);
                for j in y + 1..rows {
                    self.reset_buffer_line(j);
                }
            }
            1 => {
                self.erase_in_buffer_line(y, 0, x + 1, true);
                if x + 1 >= cols {
                    // xterm은 이 줄 번호에 ybase를 더하지 않는다(그대로 옮긴다)
                    if let Some(line) = self.b().lines.get_mut(y + 1) {
                        line.wrapped = false;
                    }
                }
                for j in (0..y).rev() {
                    self.reset_buffer_line(j);
                }
            }
            2 => {
                for j in (0..rows).rev() {
                    self.reset_buffer_line(j);
                }
            }
            3 => {
                let buf = self.b();
                let scrollback_size = buf.lines.len().saturating_sub(rows);
                if scrollback_size > 0 {
                    buf.lines.drain(0..scrollback_size);
                    buf.ybase = buf.ybase.saturating_sub(scrollback_size);
                }
            }
            _ => {}
        }
    }

    fn erase_in_line(&mut self, mode: i64) {
        let cols = self.cols;
        self.restrict_cursor(Some(cols));
        let (x, y) = (self.bi().x, self.bi().y);
        match mode {
            0 => self.erase_in_buffer_line(y, x, cols, x == 0),
            1 => self.erase_in_buffer_line(y, 0, x + 1, false),
            2 => self.erase_in_buffer_line(y, 0, cols, true),
            _ => {}
        }
    }

    fn insert_lines(&mut self, n: i64) {
        self.restrict_cursor(None);
        let (y, top, bottom, ybase) = {
            let buf = self.bi();
            (buf.y, buf.scroll_top, buf.scroll_bottom, buf.ybase)
        };
        if y > bottom || y < top {
            return;
        }
        let rows = self.rows;
        let cols = self.cols;
        let row = ybase + y;
        let bottom_abs = rows - 1 + ybase - (rows - 1 - bottom) + 1;
        // 커서부터 영역 끝까지의 줄 수를 넘는 반복은 빈 줄을 빼고 넣는 것뿐이라 결과가 같다(매개변수만큼 돌면 일이 부푼다)
        let n = n.clamp(0, (bottom - y + 1) as i64);
        let buf = self.b();
        for _ in 0..n {
            if bottom_abs - 1 < buf.lines.len() {
                buf.lines.remove(bottom_abs - 1);
            }
            buf.lines.insert(row.min(buf.lines.len()), Line::blank(cols, false));
        }
        buf.x = 0;
    }

    fn delete_lines(&mut self, n: i64) {
        self.restrict_cursor(None);
        let (y, top, bottom, ybase) = {
            let buf = self.bi();
            (buf.y, buf.scroll_top, buf.scroll_bottom, buf.ybase)
        };
        if y > bottom || y < top {
            return;
        }
        let rows = self.rows;
        let cols = self.cols;
        let row = ybase + y;
        let j = rows - 1 + ybase - (rows - 1 - bottom);
        let n = n.clamp(0, (bottom - y + 1) as i64);
        let buf = self.b();
        for _ in 0..n {
            if row < buf.lines.len() {
                buf.lines.remove(row);
            }
            buf.lines.insert(j.min(buf.lines.len()), Line::blank(cols, false));
        }
        buf.x = 0;
    }

    fn scroll_up(&mut self, n: i64) {
        let cols = self.cols;
        let buf = self.b();
        // 영역 높이를 넘는 반복은 빈 줄을 빼고 넣는 것뿐이라 결과가 같다
        let n = n.clamp(0, (buf.scroll_bottom.saturating_sub(buf.scroll_top) + 1) as i64);
        for _ in 0..n {
            let (top, bottom) = (buf.ybase + buf.scroll_top, buf.ybase + buf.scroll_bottom);
            if top < buf.lines.len() {
                buf.lines.remove(top);
            }
            buf.lines.insert(bottom.min(buf.lines.len()), Line::blank(cols, false));
        }
    }

    fn scroll_down(&mut self, n: i64) {
        let cols = self.cols;
        let buf = self.b();
        // 영역 높이를 넘는 반복은 빈 줄을 빼고 넣는 것뿐이라 결과가 같다
        let n = n.clamp(0, (buf.scroll_bottom.saturating_sub(buf.scroll_top) + 1) as i64);
        for _ in 0..n {
            let (top, bottom) = (buf.ybase + buf.scroll_top, buf.ybase + buf.scroll_bottom);
            if bottom < buf.lines.len() {
                buf.lines.remove(bottom);
            }
            buf.lines.insert(top.min(buf.lines.len()), Line::blank(cols, false));
        }
    }

    fn region_columns(&mut self, n: i64, insert: bool, at_cursor: bool) {
        let (y, top, bottom, ybase, x) = {
            let buf = self.bi();
            (buf.y, buf.scroll_top, buf.scroll_bottom, buf.ybase, buf.x)
        };
        if y > bottom || y < top {
            return;
        }
        let at = if at_cursor { x } else { 0 };
        let n = n.max(0) as usize;
        let buf = self.b();
        for row in top..=bottom {
            if let Some(line) = buf.lines.get_mut(ybase + row) {
                if insert {
                    line.insert_cells(at, n);
                } else {
                    line.delete_cells(at, n);
                }
                line.wrapped = false;
            }
        }
    }

    fn save_cursor(&mut self) {
        let (charset, dim) = (self.charset, self.cur_dim);
        let buf = self.b();
        buf.saved_x = buf.x;
        buf.saved_y = buf.ybase + buf.y;
        buf.saved_charset = charset;
        buf.saved_dim = dim;
    }

    fn restore_cursor(&mut self) {
        let buf = self.b();
        buf.x = buf.saved_x;
        buf.y = buf.saved_y.saturating_sub(buf.ybase);
        let (saved, saved_dim) = (buf.saved_charset, buf.saved_dim);
        // xterm.js는 저장한 값이 없으면 문자 집합을 "없음"으로 되돌린다
        self.charset = saved;
        self.cur_dim = saved_dim;
        self.restrict_cursor(None);
    }

    fn set_scroll_region(&mut self, params: &[i64]) {
        let rows = self.rows as i64;
        let top = params.first().copied().filter(|v| *v != 0).unwrap_or(1);
        let mut bottom = if params.len() < 2 { rows } else { params[1] };
        if params.len() < 2 || bottom > rows || bottom == 0 {
            bottom = rows;
        }
        if bottom > top {
            let buf = self.b();
            buf.scroll_top = (top - 1).max(0) as usize;
            buf.scroll_bottom = (bottom - 1) as usize;
            self.set_cursor(0, 0);
        }
    }

    fn activate_alt(&mut self) {
        if self.alt_active {
            return;
        }
        self.alt.fill_viewport_rows();
        self.alt.x = self.normal.x;
        self.alt.y = self.normal.y;
        self.alt_active = true;
    }

    fn activate_normal(&mut self) {
        if !self.alt_active {
            return;
        }
        self.normal.x = self.alt.x;
        self.normal.y = self.alt.y;
        self.alt.clear();
        self.alt_active = false;
    }

    fn soft_reset(&mut self) {
        let rows = self.rows;
        self.insert_mode = false;
        self.wraparound = true;
        self.reverse_wraparound = false;
        self.origin = false;
        self.charset = Charset::Default;
        self.charsets = [Charset::Default; 4];
        self.glevel = 0;
        // xterm의 `coreService.reset()`이 괄호 붙여 넣기 모드도 되돌리고, 글꼴 속성도 기본으로 돌린다
        self.bracketed_paste = false;
        self.cur_dim = false;
        let buf = self.b();
        buf.scroll_top = 0;
        buf.scroll_bottom = rows - 1;
        buf.saved_x = 0;
        buf.saved_y = buf.ybase;
        buf.saved_charset = Charset::Default;
        buf.saved_dim = false;
    }

    fn set_glevel(&mut self, level: usize) {
        self.glevel = level;
        self.charset = self.charsets[level];
    }

    fn set_gcharset(&mut self, level: usize, charset: Charset) {
        self.charsets[level] = charset;
        if self.glevel == level {
            self.charset = charset;
        }
    }

    fn set_private_mode(&mut self, value: i64, on: bool) {
        match value {
            2 if on => {
                for level in 0..4 {
                    self.set_gcharset(level, Charset::Default);
                }
            }
            6 => {
                self.origin = on;
                self.set_cursor(0, 0);
            }
            7 => self.wraparound = on,
            45 => self.reverse_wraparound = on,
            2004 => self.bracketed_paste = on,
            1048 => {
                if on {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1049 | 47 | 1047 => {
                if on {
                    if value == 1049 {
                        self.save_cursor();
                    }
                    self.activate_alt();
                } else {
                    self.activate_normal();
                    if value == 1049 {
                        self.restore_cursor();
                    }
                }
            }
            _ => {}
        }
    }

    fn repeat_preceding(&mut self, n: i64) {
        let join = self.preceding_join;
        if join == 0 {
            return;
        }
        let width = prop_width(join);
        let (x, y) = (self.bi().x, self.bi().y);
        let text = {
            let buf = self.bi();
            buf.lines.get(buf.ybase + y).map(|line| {
                let at = x.saturating_sub(width);
                match line.cells.get(at) {
                    Some(cell) if cell.combined.is_some() => cell.combined.clone().unwrap_or_default(),
                    Some(cell) if cell.cp != 0 => char::from_u32(cell.cp).map(String::from).unwrap_or_default(),
                    _ => String::new(),
                }
            })
        };
        let Some(text) = text else { return };
        let one: Vec<u32> = text.chars().map(u32::from).collect();
        let mut data = Vec::new();
        for _ in 0..n.max(1) {
            data.extend_from_slice(&one);
        }
        self.print_run(&data);
    }

    fn cursor_position(&mut self, params: &[i64]) {
        let col = if params.len() >= 2 { params[1].max(0) } else { 0 };
        let col = if col == 0 { 1 } else { col };
        let row = params.first().copied().filter(|v| *v != 0).unwrap_or(1);
        self.set_cursor(col - 1, row - 1);
    }

    fn select_charset(&mut self, intermediates: &[u8], flag: u8) {
        let Some(&marker) = intermediates.first() else { return };
        if intermediates.len() != 1 || marker == b'/' {
            return;
        }
        let Some((_, level)) = GLEVEL_OF.iter().find(|(m, _)| *m == marker) else { return };
        let charset = match flag {
            b'0' => Charset::Dec,
            b'A' => Charset::Uk,
            _ => Charset::Default,
        };
        self.set_gcharset(*level, charset);
    }
}

fn dec_special(code: u32) -> Option<u32> {
    let ch = char::from_u32(code)?;
    Some(match ch {
        '`' => 0x25c6,
        'a' => 0x2592,
        'b' => 0x2409,
        'c' => 0x240c,
        'd' => 0x240d,
        'e' => 0x240a,
        'f' => 0x00b0,
        'g' => 0x00b1,
        'h' => 0x2424,
        'i' => 0x240b,
        'j' => 0x2518,
        'k' => 0x2510,
        'l' => 0x250c,
        'm' => 0x2514,
        'n' => 0x253c,
        'o' => 0x23ba,
        'p' => 0x23bb,
        'q' => 0x2500,
        'r' => 0x23bc,
        's' => 0x23bd,
        't' => 0x251c,
        'u' => 0x2524,
        'v' => 0x2534,
        'w' => 0x252c,
        'x' => 0x2502,
        'y' => 0x2264,
        'z' => 0x2265,
        '{' => 0x03c0,
        '|' => 0x2260,
        '}' => 0x00a3,
        '~' => 0x00b7,
        _ => return None,
    })
}

/// xterm `_extractColor`가 색 매개변수에서 먹는 (다음) 매개변수의 수. 색 값은 이 해석기가 쓰지 않아 건너뛰는 수만 같게 센다.
/// `parts`는 매개변수마다 [값, 콜론으로 이은 하위 값…]이다
fn extract_color_advance(parts: &[Vec<i64>], pos: usize) -> usize {
    // [대상, 색 공간, 무시, 값, 값, 값]
    let mut accu: [i64; 6] = [0, 0, -1, 0, 0, 0];
    let mut c_space = 0usize;
    let mut advance = 0usize;
    loop {
        accu[advance + c_space] = parts[pos + advance][0];
        if parts[pos + advance].len() > 1 {
            let subs = &parts[pos + advance][1..];
            let mut i = 0usize;
            loop {
                if accu[1] == 5 {
                    c_space = 1;
                }
                let index = advance + i + 1 + c_space;
                if index < accu.len() {
                    accu[index] = subs[i];
                }
                i += 1;
                if !(i < subs.len() && i + advance + 1 + c_space < accu.len()) {
                    break;
                }
            }
            break;
        }
        // 세미콜론 모양에서 색 방식이 정해지면 일찍 끝낸다
        if (accu[1] == 5 && advance + c_space >= 2) || (accu[1] == 2 && advance + c_space >= 5) {
            break;
        }
        if accu[1] != 0 {
            c_space = 1;
        }
        advance += 1;
        if !(advance + pos < parts.len() && advance + c_space < accu.len()) {
            break;
        }
    }
    advance
}

// ───────────────────────── vte 연결 ─────────────────────────

impl vte::Perform for Term {
    fn print(&mut self, c: char) {
        let code = u32::from(c);
        if code == 0x7f {
            // DEL은 출력 묶음을 끊고 건너뛴다(xterm의 print 묶음은 0x7f에서 끝난다). 앞 글자와 붙는 상태는 지키지 않아도 된다: 묶음 끝에서 저장한다
            self.flush_run();
            return;
        }
        self.run.push(code);
    }

    fn execute(&mut self, byte: u8) {
        self.flush_run();
        match byte {
            0x0a | 0x0b | 0x0c => self.line_feed(),
            0x0d => self.b().x = 0,
            0x08 => self.backspace(),
            0x09 => self.tab(),
            0x0e => self.set_glevel(1),
            0x0f => self.set_glevel(0),
            _ => {}
        }
        self.preceding_join = 0;
    }

    fn csi_dispatch(&mut self, params: &vte::Params, intermediates: &[u8], ignore: bool, action: char) {
        self.flush_run();
        let flat: Vec<i64> = params.iter().map(|part| i64::from(part.first().copied().unwrap_or(0))).collect();
        let list: Vec<i64> = if flat.is_empty() { vec![0] } else { flat };
        if !ignore {
            let n = list.first().copied().filter(|v| *v != 0).unwrap_or(1);
            let first = list[0];
            match (intermediates, action) {
                ([], '@') => {
                    self.restrict_cursor(None);
                    let x = self.bi().x;
                    if let Some(line) = self.line_mut(self.bi().y) {
                        line.insert_cells(x, n as usize);
                    }
                }
                ([b' '], '@') => self.scroll_columns(n, false),
                ([], 'A') => self.cursor_up(n),
                ([b' '], 'A') => self.scroll_columns(n, true),
                ([], 'B') => self.cursor_down(n),
                ([], 'C') => self.move_cursor(n, 0),
                ([], 'D') => self.move_cursor(-n, 0),
                ([], 'E') => {
                    self.cursor_down(n);
                    self.b().x = 0;
                }
                ([], 'F') => {
                    self.cursor_up(n);
                    self.b().x = 0;
                }
                ([], 'G') | ([], '`') => {
                    let y = self.bi().y as i64;
                    self.set_cursor(n - 1, y);
                }
                ([], 'H') | ([], 'f') => self.cursor_position(&list),
                ([], 'I') => {
                    if self.bi().x < self.cols {
                        for _ in 0..n {
                            let x = self.bi().x;
                            let next = self.bi().next_stop(x);
                            self.b().x = next;
                        }
                    }
                }
                ([], 'J') | ([b'?'], 'J') => self.erase_in_display(first),
                ([], 'K') | ([b'?'], 'K') => self.erase_in_line(first),
                ([], 'L') => self.insert_lines(n),
                ([], 'M') => self.delete_lines(n),
                ([], 'P') => {
                    self.restrict_cursor(None);
                    let x = self.bi().x;
                    if let Some(line) = self.line_mut(self.bi().y) {
                        line.delete_cells(x, n as usize);
                    }
                }
                ([], 'S') => self.scroll_up(n),
                ([], 'T') => self.scroll_down(n),
                ([], 'X') => {
                    self.restrict_cursor(None);
                    let x = self.bi().x;
                    if let Some(line) = self.line_mut(self.bi().y) {
                        line.replace_cells(x, x + n as usize);
                    }
                }
                ([], 'Z') => {
                    if self.bi().x < self.cols {
                        for _ in 0..n {
                            let x = self.bi().x;
                            let prev = self.bi().prev_stop(x);
                            self.b().x = prev;
                        }
                    }
                }
                ([], 'a') => self.move_cursor(n, 0),
                ([], 'b') => self.repeat_preceding(n),
                ([], 'd') => {
                    let x = self.bi().x as i64;
                    self.set_cursor(x, n - 1);
                }
                ([], 'e') => self.move_cursor(0, n),
                ([], 'g') => {
                    let x = self.bi().x;
                    if first == 0 {
                        self.b().tabs.remove(&x);
                    } else if first == 3 {
                        self.b().tabs.clear();
                    }
                }
                ([], 'h') => {
                    for value in &list {
                        match value {
                            4 => self.insert_mode = true,
                            20 => self.convert_eol = true,
                            _ => {}
                        }
                    }
                }
                ([], 'l') => {
                    for value in &list {
                        match value {
                            4 => self.insert_mode = false,
                            20 => self.convert_eol = false,
                            _ => {}
                        }
                    }
                }
                ([b'?'], 'h') => {
                    for value in &list {
                        self.set_private_mode(*value, true);
                    }
                }
                ([b'?'], 'l') => {
                    for value in &list {
                        self.set_private_mode(*value, false);
                    }
                }
                ([], 'm') => self.sgr(params),
                ([b'!'], 'p') => self.soft_reset(),
                ([], 'r') => self.set_scroll_region(&list),
                ([], 's') => self.save_cursor(),
                ([], 'u') => self.restore_cursor(),
                ([b'\''], '}') => self.region_columns(n, true, true),
                ([b'\''], '~') => self.region_columns(n, false, true),
                _ => {}
            }
        }
        self.preceding_join = 0;
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        self.flush_run();
        if !ignore {
            match (intermediates, byte) {
                ([], b'7') => self.save_cursor(),
                ([], b'8') => self.restore_cursor(),
                ([], b'D') => self.index(),
                ([], b'E') => {
                    self.b().x = 0;
                    self.index();
                }
                ([], b'H') => {
                    let x = self.bi().x;
                    self.b().tabs.insert(x);
                }
                ([], b'M') => self.reverse_index(),
                ([], b'c') => self.full_reset(),
                ([], b'n') => self.set_glevel(2),
                ([], b'o') | ([], b'|') => self.set_glevel(3),
                ([], b'}') => self.set_glevel(2),
                ([], b'~') => self.set_glevel(1),
                ([b'%'], b'@') | ([b'%'], b'G') => {
                    self.charset = Charset::Default;
                    self.charsets = [Charset::Default; 4];
                    self.glevel = 0;
                }
                ([b'#'], b'8') => self.screen_alignment(),
                ([marker], flag) if matches!(*marker, b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/') => self.select_charset(intermediates, flag),
                _ => {}
            }
        }
        self.preceding_join = 0;
    }

    fn osc_dispatch(&mut self, _params: &[&[u8]], _bell_terminated: bool) {
        self.flush_run();
        self.preceding_join = 0;
    }

    fn hook(&mut self, _params: &vte::Params, _intermediates: &[u8], _ignore: bool, _action: char) {
        self.flush_run();
        self.preceding_join = 0;
    }
}

impl Term {
    /// CSI m(글꼴 속성). 이 해석기가 보는 것은 흐림(SGR 2)뿐이다: 0은 모두 되돌리고 2는 켜고 22는 끈다.
    /// 38·48·58(색)은 뒤따르는 매개변수를 먹으므로(`_extractColor`) 그 안의 `2`가 흐림이 되지 않게 먹는 수를 같은 규칙으로 센다
    fn sgr(&mut self, params: &vte::Params) {
        let parts: Vec<Vec<i64>> = params.iter().map(|part| part.iter().map(|value| i64::from(*value)).collect()).collect();
        if parts.is_empty() {
            self.cur_dim = false;
            return;
        }
        let mut at = 0usize;
        while at < parts.len() {
            match parts[at][0] {
                0 | 22 => self.cur_dim = false,
                2 => self.cur_dim = true,
                38 | 48 | 58 => at += extract_color_advance(&parts, at),
                _ => {}
            }
            at += 1;
        }
    }

    /// CSI ` `@ / ` `A (scrollLeft·scrollRight)
    fn scroll_columns(&mut self, n: i64, right: bool) {
        self.region_columns(n, right, false);
    }

    fn screen_alignment(&mut self) {
        self.set_cursor(0, 0);
        let rows = self.rows;
        let (ybase, y, dim) = (self.bi().ybase, self.bi().y, self.cur_dim);
        let buf = self.b();
        for offset in 0..rows {
            if let Some(line) = buf.lines.get_mut(ybase + y + offset) {
                for cell in &mut line.cells {
                    *cell = Cell { cp: u32::from(b'E'), combined: None, width: 1, dim };
                }
                line.wrapped = false;
            }
        }
        self.set_cursor(0, 0);
    }
}

// ───────────────────────── 공개 ─────────────────────────

/// 화면을 만들 때 고르는 것
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenOptions {
    pub scrollback: usize,
    pub unicode: Unicode,
}

impl Default for ScreenOptions {
    fn default() -> Self {
        ScreenOptions { scrollback: SCROLLBACK_LINES, unicode: Unicode::V6 }
    }
}

/// 헤드리스 xterm과 같은 규칙으로 출력을 해석하는 화면. `cols`·`rows`는 2·1 아래로 내려가지 않는다
pub struct Screen {
    parser: vte::Parser,
    decoder: Utf8Decoder,
    term: Term,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        Screen::with_options(cols, rows, ScreenOptions::default())
    }

    /// 줄 수의 상한(스크롤백)과 글자 너비 방식을 고른다. 쓰다 만 글의 입력창 화면은 스크롤백 0·유니코드 11이다(Node `DraftScreen`)
    pub fn with_options(cols: usize, rows: usize, options: ScreenOptions) -> Self {
        let (cols, rows) = (cols.max(MIN_COLS), rows.max(MIN_ROWS));
        Screen { parser: vte::Parser::new(), decoder: Utf8Decoder::default(), term: Term::new(cols, rows, options.scrollback, options.unicode) }
    }

    /// 입력창 읽기용 화면의 줄들(Node `DraftScreen.lines`): 일반 화면이 아니라 지금 **보이는** 화면(`rows`줄)을 줄마다 칸을 따라 읽는다.
    /// 너비 0인 칸은 건너뛰고, 흐린 칸은 공백, 빈 칸도 공백이며, 줄 끝의 공백(JS `\s`)은 뗀다. 이어진 줄을 잇지 않는다
    pub fn draft_lines(&self) -> Vec<String> {
        let buf = self.term.bi();
        let mut out = Vec::with_capacity(self.term.rows);
        for y in 0..self.term.rows {
            let mut text = String::new();
            if let Some(line) = buf.lines.get(buf.ybase + y) {
                for cell in line.cells.iter().take(self.term.cols) {
                    if cell.width == 0 {
                        continue;
                    }
                    if cell.dim {
                        text.push(' ');
                    } else if let Some(combined) = &cell.combined {
                        // `getChars() || ' '`: 글자가 비어 있으면 공백
                        if combined.is_empty() {
                            text.push(' ');
                        } else {
                            text.push_str(combined);
                        }
                    } else if cell.cp != 0 {
                        text.push(char::from_u32(cell.cp).unwrap_or('\u{fffd}'));
                    } else {
                        text.push(' ');
                    }
                }
            }
            out.push(jangseung_guard::js::trim_end(&text).to_owned());
        }
        out
    }

    /// 화면이 괄호 붙여 넣기(DECSET 2004)를 받는 상태인가
    pub fn bracketed_paste(&self) -> bool {
        self.term.bracketed_paste
    }

    /// 지금 일반 화면인가(대체 화면이 아니다)
    pub fn is_normal_screen(&self) -> bool {
        !self.term.alt_active
    }

    /// 출력 한 덩어리를 해석한다(덩어리 경계에서 잘린 글자·시퀀스는 다음 덩어리로 이어진다)
    pub fn write(&mut self, bytes: &[u8]) {
        let decoded = self.decoder.decode(bytes);
        if decoded.is_empty() {
            return;
        }
        let mut text = String::with_capacity(decoded.len());
        for code in decoded {
            match code {
                // 8비트 C1은 7비트 짝(ESC + 글자)으로 바꿔 먹인다. xterm은 상태와 상관없이 같은 뜻으로 읽는다. 짝이 없는 것은 버린다
                0x84 => text.push_str("\x1bD"),
                0x85 => text.push_str("\x1bE"),
                0x88 => text.push_str("\x1bH"),
                0x90 => text.push_str("\x1bP"),
                0x98 => text.push_str("\x1bX"),
                0x9b => text.push_str("\x1b["),
                0x9c => text.push_str("\x1b\\"),
                0x9d => text.push_str("\x1b]"),
                0x9e => text.push_str("\x1b^"),
                0x9f => text.push_str("\x1b_"),
                0x80..=0x9f => {}
                _ => {
                    if let Some(c) = char::from_u32(code) {
                        text.push(c);
                    }
                }
            }
        }
        self.parser.advance(&mut self.term, text.as_bytes());
        self.term.flush_run();
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(cols, rows);
    }

    /// 화면의 글: 일반 화면의 줄들(대체 화면이 떠 있으면 그 앞의 일반 화면). 이어진 줄은 하나로 잇고 끝의 빈 줄은 뺀다(Node `#screenText`)
    pub fn screen_text(&self) -> String {
        let buf = &self.term.normal;
        let mut lines: Vec<String> = Vec::new();
        for (index, line) in buf.lines.iter().enumerate() {
            let continues = buf.lines.get(index + 1).is_some_and(|next| next.wrapped);
            let text = line.translate_to_string(!continues);
            if line.wrapped && !lines.is_empty() {
                lines.last_mut().expect("비어 있지 않다").push_str(&text);
            } else {
                lines.push(text);
            }
        }
        while lines.last().is_some_and(|line| jangseung_guard::js::trim(line).is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// 시험용: 현재 크기
    pub fn size(&self) -> (usize, usize) {
        (self.term.cols, self.term.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(cols: usize, rows: usize, input: &str) -> String {
        let mut screen = Screen::new(cols, rows);
        screen.write(input.as_bytes());
        screen.screen_text()
    }

    #[test]
    fn 단순_줄과_끝의_빈_줄() {
        // 찍은 공백은 내용이라 남는다(xterm과 같다). 끝의 빈 줄만 버린다
        assert_eq!(text_of(20, 5, "a\r\nb  \r\n\r\n"), "a\nb  ");
    }

    #[test]
    fn 이어진_줄은_하나로_잇는다() {
        assert_eq!(text_of(5, 5, "abcdefgh"), "abcdefgh");
    }

    #[test]
    fn 넓은_글자는_두_칸() {
        assert_eq!(text_of(4, 3, "가나다"), "가나다");
    }

    #[test]
    fn 대체_화면_앞의_일반_화면을_읽는다() {
        assert_eq!(text_of(20, 5, "before\r\n\x1b[?1049hALT\x1b[2J"), "before");
    }
}
