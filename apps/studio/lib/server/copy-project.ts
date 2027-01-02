import { cp, lstat, readlink, realpath, symlink } from 'node:fs/promises';
import path from 'node:path';

/** 복사에서 빼는 이름(생성물). 원본의 절대 경로 글자 전체에서 찾는다 */
const GENERATED = /[/\\](node_modules|\.next|build|\.gradle|\.venv)([/\\]|$)/;

/**
 * git 저장소가 아닌 프로젝트를 세션 폴더(이미 있는 빈 폴더)에 복사한다. 링크는 git으로 복제한 세션과 같게 글자 그대로 옮긴다.
 * `cp`에 맡기면 상대 링크가 원본을 가리키는 절대 링크로 바뀌어, 세션에서 그 링크에 쓴 것이 원본을 바꾼다.
 * 원본 폴더 안을 가리키는 절대 링크만 복사본의 같은 자리로 바꾼다. Rust 엔진의 `workdir_files.rs`와 같은 규칙이다
 */
export async function copyProject(source: string, dest: string): Promise<void> {
  const realSource = await realpath(source);
  await cp(source, dest, {
    recursive: true,
    filter: async (file, to) => {
      if (GENERATED.test(file)) return false;
      if (file === source || !(await lstat(file)).isSymbolicLink()) return true;
      const target = await readlink(file);
      const inside = path.isAbsolute(target) ? await insideSource(source, realSource, target) : undefined;
      await symlink(inside === undefined ? target : path.join(dest, inside), to);
      return false;
    },
  });
}

/** 절대 경로가 원본 폴더 안이면 원본 기준 상대 경로. 원본을 다른 이름(`/tmp`처럼 상위 폴더가 링크)으로 적은 것도 알아보되, 가리키는 마지막 항목이 링크인지는 따라가 보지 않는다 */
async function insideSource(source: string, realSource: string, target: string): Promise<string | undefined> {
  const named = relativeInside(source, target) ?? relativeInside(realSource, target);
  if (named !== undefined) return named;
  for (let parent = path.dirname(target), rest = path.basename(target); ; rest = path.join(path.basename(parent), rest), parent = path.dirname(parent)) {
    const real = await realpath(parent).catch(() => undefined);
    if (real !== undefined) return relativeInside(realSource, path.join(real, rest));
    if (parent === path.dirname(parent)) return undefined;
  }
}

function relativeInside(root: string, target: string): string | undefined {
  const relative = path.relative(root, target);
  return relative === '..' || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative) ? undefined : relative;
}
