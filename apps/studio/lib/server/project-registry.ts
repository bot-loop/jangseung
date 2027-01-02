/**
 * 아무 폴더나 프로젝트로 등록한다(ADR-067). 등록한 폴더 목록은 `~/.config/jangseung/projects.json`(옛 `~/.config/b-studio/projects.json`만 있으면 그것. JANGSEUNG_PROJECT_REGISTRY로 바꿈)에 둔다.
 * 폴더에 studio.yaml이 없으면 project-detect가 제안한 파일을 폴더에 쓰고, git 저장소면 `.git/info/exclude`로 추적에서 뺀다
 * (저장소의 기록·상태는 바뀌지 않는다). 개인 PC 전용이다 — 서버가 아무 경로나 읽고 쓰게 되므로 로컬 폴더를 허용한 모드에서만 쓴다.
 */
import { createHash } from 'node:crypto';
import { lstat, mkdir, readdir, readFile, stat, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { getSystemErrorMap } from 'node:util';
import { native } from '@jangseung/sandbox';
import { pickDataPath } from '@jangseung/spec/data-dirs';
import { loadProject } from '@jangseung/spec';
import { StudioError } from './errors';
import { detectProject, GENERATED_COMPOSE, GENERATED_DOCKERFILE, generateFiles, SPEC_FILE, withWorkspace, type GeneratedFile, type ProjectDetection } from './project-detect';
import { writeServiceSelection } from './service-selection';
import { readEnv } from '@jangseung/spec/env';
import { writeDurable } from '@jangseung/spec/durable-write';

export interface RegisteredProject {
  id: string;
  /** 절대 경로 */
  path: string;
  addedAt: string;
  /**
   * b-studio가 마지막으로 이 폴더에 쓴 생성 파일의 내용 해시(경로 → sha256, ADR-101). "생성 파일 다시 만들기"가
   * 디스크의 지금 내용과 비교해, 사람이 그사이 손으로 고쳤는지(해시가 다르면 손으로 고친 것)를 판단하는 기준이다.
   * 직접 만든 studio.yaml을 쓰는 프로젝트(hasSpec)는 애초에 쓴 파일이 없어 이 값이 비어 있다.
   */
  generatedHashes?: Record<string, string>;
}

export const PROJECT_ID = /^[a-z0-9][a-z0-9-]*$/;

export function registryPath(env: Record<string, string | undefined> = process.env): string {
  return path.resolve(readEnv(env, 'JANGSEUNG_PROJECT_REGISTRY')?.trim() || pickDataPath(path.join(homedir(), '.config'), 'projects.json'));
}

function isEntry(entry: unknown): entry is RegisteredProject {
  const value = entry as Partial<RegisteredProject> | null | undefined;
  return typeof value?.id === 'string' && typeof value.path === 'string' && PROJECT_ID.test(value.id);
}

/** 목록을 보여 주는 읽기. 읽지 못하는 파일은 빈 목록이다. 파일을 바꾸는 쪽은 이 결과를 쓰지 않는다(readRegistryForWrite) */
export async function readRegistry(file = registryPath()): Promise<RegisteredProject[]> {
  return readRegistryForWrite(file).then(
    (data) => data.projects.filter(isEntry),
    () => [],
  );
}

/**
 * 바꾸기 전의 읽기. 파일이 없거나 비었을 때만 빈 목록이고, 읽지 못하거나 꼴이 다르면 던진다 — 빈 목록으로 보고 덮어쓰면 등록이 모두 사라진다.
 * 항목과 다른 필드는 읽지 않는 것까지 그대로 돌려줘, 다시 쓸 때 남는다
 */
export async function readRegistryForWrite(file = registryPath()): Promise<{ projects: unknown[] }> {
  const broken = (reason: string) => new Error(`프로젝트 등록 파일을 읽지 못해 바꾸지 않았습니다(${reason}): ${file}`);
  let text: string;
  try {
    text = await readFile(file, 'utf8');
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'ENOENT') return { projects: [] };
    throw broken(code ?? '읽기 실패');
  }
  if (!text) return { projects: [] };
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    throw broken('JSON이 아닙니다. 파일을 고친 뒤 다시 하세요');
  }
  const projects = typeof data === 'object' && data !== null && !Array.isArray(data) ? ((data as { projects?: unknown }).projects ?? []) : undefined;
  if (!Array.isArray(projects)) throw broken('projects 배열이 아닙니다. 파일을 고친 뒤 다시 하세요');
  return { ...(data as object), projects };
}

const queues = new Map<string, Promise<unknown>>();

/**
 * 등록 파일을 바꾼다. 같은 파일의 읽기-고치기-쓰기는 이 프로세스 안에서 한 줄로 선다(겹치면 늦게 쓴 쪽이 앞의 항목을 지운다).
 * change가 undefined를 주면 쓰지 않는다
 */
async function updateRegistry(file: string, change: (projects: unknown[]) => Promise<unknown[] | undefined> | unknown[] | undefined): Promise<void> {
  const run = async () => {
    const data = await readRegistryForWrite(file);
    const projects = await change(data.projects);
    if (projects) await writeRegistry({ ...data, version: 1, projects }, file);
  };
  const key = path.resolve(file);
  const next = (queues.get(key) ?? Promise.resolve()).then(run, run);
  queues.set(key, next);
  await next;
}

async function writeRegistry(data: { version: 1; projects: unknown[] }, file: string): Promise<void> {
  await mkdir(path.dirname(file), { recursive: true });
  await writeDurable(file, `${JSON.stringify(data, null, 2)}\n`);
}

function sha256(content: string): string {
  return createHash('sha256').update(content).digest('hex');
}

/** 이번에 쓴 생성 파일의 해시를 그 프로젝트의 레지스트리 항목에 남긴다(다음 "생성 파일 다시 만들기"가 손으로 고친 파일을 가려내는 기준) */
async function recordGeneratedHashes(id: string, files: readonly GeneratedFile[], file = registryPath()): Promise<void> {
  if (files.length === 0) return;
  await updateRegistry(file, (projects) => projects.map((entry) => (isEntry(entry) && entry.id === id ? { ...entry, generatedHashes: { ...entry.generatedHashes, ...hashesOf(files) } } : entry)));
}

function hashesOf(files: readonly GeneratedFile[]): Record<string, string> {
  return Object.fromEntries(files.map((entry) => [entry.path, sha256(entry.content)]));
}

/** 폴더 이름으로 id를 만든다. 다른 프로젝트와 겹치면 뒤에 번호를 붙인다 */
export function projectIdFor(folder: string, taken: ReadonlySet<string>): string {
  const base =
    path
      .basename(folder)
      .toLowerCase()
      .replace(/[^a-z0-9-]+/g, '-')
      .replace(/^-+|-+$/g, '') || 'project';
  let id = PROJECT_ID.test(base) ? base : `p-${base}`;
  for (let index = 2; taken.has(id); index++) id = `${base}-${index}`;
  return id;
}

export interface FolderProposal {
  detection: ProjectDetection;
  /** 쓸 파일(이미 studio.yaml이 있으면 비어 있다) */
  files: GeneratedFile[];
  /** 이미 등록한 폴더면 그 id */
  registeredId?: string;
}

/** 지원 스택이 아닌 폴더를 코드·테스트만으로 등록하는 선택(#946). test는 workflow.tests에 그대로 들어가는 exec 꼴 명령이다 */
export interface WorkspaceChoice {
  test: readonly string[];
}

/** 등록하기 전에 무엇을 할지 보여 준다(쓰지 않는다). workspace를 주면 그 선택으로 만들 파일까지 보여 준다 */
export async function proposeFolder(folder: string, file = registryPath(), { workspace }: { workspace?: WorkspaceChoice } = {}): Promise<FolderProposal> {
  const found = await detectProject(folder);
  const detection = workspace ? withWorkspace(found, workspace.test) : found;
  const registered = (await readRegistry(file)).find((entry) => entry.path === detection.folder);
  return { detection, files: generateFiles(detection), ...(registered ? { registeredId: registered.id } : {}) };
}

/**
 * 폴더를 등록한다. 제안 파일을 쓰고(사용자 파일은 덮어쓰지 않는다) git 추적에서 뺀 뒤, b-studio가 실제로 읽을 수 있는지 확인하고 목록에 올린다.
 * takenIds는 다른 곳(예제 폴더)의 프로젝트 id. 같은 폴더를 다시 등록하면 기존 id를 돌려준다.
 * selectedInfra를 주면(폴더 열기 미리보기의 체크박스, ADR-083) 그 부가 서비스만 기본으로 띄우도록 서비스 선택을 저장한다.
 * 주지 않으면 detection.defaultInfra(앱이 기대는 부가 서비스의 닫힘)를 쓴다 — 아무도 기대지 않는 부가 서비스는 기본으로 뜨지 않는다.
 * 두 단계 탐색이 찾은, defaultSelected: false가 붙은 서비스(이미 찾은 서비스 하위의 또 다른 빌드)도 같은 식으로 처음부터 꺼 둔다.
 * workspace를 주면(#946) 지원 스택이 아닌 폴더를 코드·테스트만으로 등록한다. 테스트 명령이 비면 거절한다
 */
export async function registerFolder(
  folder: string,
  takenIds: ReadonlySet<string>,
  file = registryPath(),
  { selectedInfra, workspace }: { selectedInfra?: readonly string[]; workspace?: WorkspaceChoice } = {},
): Promise<{ id: string; created: boolean; written: string[]; excluded: boolean }> {
  // 등록 파일을 바꿀 수 없으면 폴더에도 쓰지 않는다
  await readRegistryForWrite(file);
  const proposal = await proposeFolder(folder, file, workspace ? { workspace } : {});
  const root = proposal.detection.folder;
  const { written, excluded } = await prepareFolder(proposal);

  let id = '';
  let created = false;
  await updateRegistry(file, (projects) => {
    const entries = projects.filter(isEntry);
    const existing = entries.find((entry) => entry.path === root);
    id = existing?.id ?? projectIdFor(root, new Set([...takenIds, ...entries.map((entry) => entry.id)]));
    created = !existing;
    return existing ? undefined : [...projects, { id, path: root, addedAt: new Date().toISOString() }];
  });
  // 이번에 쓴 파일의 해시를 남겨 둬야 나중에 "생성 파일 다시 만들기"가 사람이 손으로 고친 파일을 가려낼 수 있다
  await recordGeneratedHashes(id, proposal.files, file);

  // 두 단계 탐색(apps/* 등)으로 이미 찾은 서비스 하위의 또 다른 빌드까지 넣었을 때는 defaultSelected: false가 붙는다
  // (예: commerce/consumer-app) — 그런 서비스가 있으면 부가 서비스가 없어도 선택을 적어 기본으로 띄우지 않는다
  const hasOptedOutService = proposal.detection.services.some((service) => service.defaultSelected === false);
  if (proposal.detection.infra.length > 0 || hasOptedOutService) {
    const infraSelected = new Set(selectedInfra ?? proposal.detection.defaultInfra);
    const selected = [
      ...proposal.detection.services.filter((service) => service.defaultSelected !== false).map((service) => service.name),
      ...proposal.detection.infra.filter((service) => infraSelected.has(service.name)).map((service) => service.name),
    ];
    await writeServiceSelection(id, selected);
  }

  return { id, created, written, excluded };
}

/** 제안 파일을 쓰고(사용자 파일은 덮어쓰지 않는다) git 추적에서 뺀 뒤 b-studio가 읽을 수 있는지 확인한다. 등록과 다시 잇기가 같이 쓴다 */
async function prepareFolder(proposal: FolderProposal): Promise<{ written: string[]; excluded: boolean }> {
  const root = proposal.detection.folder;
  if (!proposal.detection.hasSpec && proposal.files.length === 0) {
    throw new Error(proposal.detection.warnings[0] ?? '이 폴더에서 돌릴 서비스를 찾지 못했습니다');
  }

  await assertPlacesWritable(root, proposal.files);
  for (const generated of proposal.files) await writeGeneratedFile(root, generated);
  const written = proposal.files.map((generated) => generated.path);
  const excluded = written.length > 0 ? await excludeFromGit(root, written) : false;

  // b-studio가 실제로 읽을 수 있어야 등록한다(틀린 추측이면 여기서 이유와 함께 멈춘다)
  await loadProject(root);
  return { written, excluded };
}

const placeRefusal = (file: string) => new StudioError(400, `${file}이(가) 링크이거나 일반 파일이 아니라 쓰지 않았습니다. 지운 뒤 다시 여세요`);
const specExists = () => new Error(`${SPEC_FILE}이 이미 있습니다. 새로 고침한 뒤 다시 여세요`);

/** 만들 파일의 자리를 모두 먼저 본다. 하나라도 쓸 수 없으면 던져, 하나도 쓰지 않게 한다 */
async function assertPlacesWritable(root: string, files: readonly GeneratedFile[]): Promise<void> {
  for (const { path: file } of files) {
    const target = path.join(root, file);
    const info = await lstat(target).catch(() => undefined);
    if (!info) continue;
    if (!info.isFile() && !info.isDirectory()) throw placeRefusal(file);
    // 사용자가 만든 studio.yaml은 덮어쓰지 않는다(여기 오기 전에 hasSpec으로 걸러지지만 경쟁을 막는다). 우리 이름의 파일만 다시 쓴다
    if (file === SPEC_FILE) throw specExists();
    if (info.isDirectory()) throw new Error(`EISDIR: illegal operation on a directory, open '${target}'`);
  }
}

/**
 * 만들 파일 하나를 쓴다. 자리를 본 뒤에 바뀌었을 수 있으므로 studio.yaml은 없을 때만 만들고(늘 폴더 맨 위다), 나머지는 상위 폴더부터 링크 없이 내려가 쓴다.
 * Rust 엔진의 `project_registry.rs`와 같은 규칙이다
 */
export async function writeGeneratedFile(root: string, { path: file, content }: GeneratedFile): Promise<void> {
  const target = path.join(root, file);
  if (file === SPEC_FILE) {
    return writeFile(target, content, { flag: 'wx' }).catch((error: NodeJS.ErrnoException) => {
      throw error.code === 'EEXIST' ? specExists() : error;
    });
  }
  await native.workspaceWriteProjectFile(root, file, Buffer.from(content), false).catch(({ message }: Error) => {
    if (message === 'LINK' || message === 'NOT_REGULAR' || message === 'OS:ENXIO') throw placeRefusal(file);
    const [code, text] = [...getSystemErrorMap().values()].find(([name]) => message === `OS:${name}`) ?? [message, '쓰지 못했습니다'];
    throw new Error(`${code}: ${text}, open '${target}'`);
  });
}

/**
 * 등록한 프로젝트의 폴더를 새 자리로 바꾼다(id 유지). 폴더 검사·파일 쓰기는 등록과 같다.
 * assertAllowed는 폴더에 쓰기 전과 등록 파일을 바꾸기 직전에 불려, 거절하려면 던진다. 등록에 없는 id면 undefined
 */
export async function relinkFolder(
  id: string,
  folder: string,
  { workspace, assertAllowed, file = registryPath() }: { workspace?: WorkspaceChoice; assertAllowed: (root: string, entries: readonly RegisteredProject[]) => Promise<void>; file?: string },
): Promise<{ id: string; path: string; written: string[]; excluded: boolean } | undefined> {
  const before = (await readRegistryForWrite(file)).projects.filter(isEntry);
  if (!before.some((entry) => entry.id === id)) return undefined;
  const proposal = await proposeFolder(folder, file, workspace ? { workspace } : {});
  const root = proposal.detection.folder;
  await assertAllowed(root, before);
  const { written, excluded } = await prepareFolder(proposal);

  let found = false;
  await updateRegistry(file, async (projects) => {
    await assertAllowed(root, projects.filter(isEntry));
    found = projects.some((entry) => isEntry(entry) && entry.id === id);
    if (!found) return undefined;
    return projects.map((entry) =>
      isEntry(entry) && entry.id === id
        ? { ...entry, path: root, ...(proposal.files.length > 0 ? { generatedHashes: { ...entry.generatedHashes, ...hashesOf(proposal.files) } } : {}) }
        : entry,
    );
  });
  return found ? { id, path: root, written, excluded } : undefined;
}

/** 목록에서만 뺀다. 폴더와 만든 파일은 그대로 둔다 */
export async function unregisterProject(id: string, file = registryPath()): Promise<boolean> {
  let removed = false;
  await updateRegistry(file, (projects) => {
    const next = projects.filter((entry) => !(isEntry(entry) && entry.id === id));
    removed = next.length !== projects.length;
    return removed ? next : undefined;
  });
  return removed;
}

/**
 * 만든 파일을 git 추적에서 뺀다. `.git/info/exclude`는 저장소에 커밋되지 않는 개인 무시 목록이라 저장소 기록이 바뀌지 않는다.
 * git 저장소가 아니거나 워크트리(.git이 파일)면 빼지 않고 false를 돌려준다.
 * 압축 파일로 받은 폴더에는 `.git`도 들어올 수 있으므로 쓸 때는 링크를 따라가지 않는다. 링크면 그 너머를 고치지 않고 false다(등록은 막지 않는다).
 * 줄이 이미 있는지는 git이 읽는 내용으로 보므로 링크를 따라가 읽는다
 */
export async function excludeFromGit(root: string, files: readonly string[]): Promise<boolean> {
  const gitDir = path.join(root, '.git');
  if (!(await stat(gitDir).then((info) => info.isDirectory(), () => false))) return false;
  const excludeFile = path.join(gitDir, 'info', 'exclude');
  const current = (await readFile(excludeFile, 'utf8').catch(() => '')) ?? '';
  const lines = new Set(current.split('\n').map((line) => line.trim()));
  const wanted = files.map((file) => (file.endsWith(GENERATED_DOCKERFILE) ? GENERATED_DOCKERFILE : `/${file}`));
  const missing = [...new Set(wanted)].filter((line) => !lines.has(line));
  if (missing.length === 0) return true;
  const prefix = current.length > 0 && !current.endsWith('\n') ? '\n' : '';
  // 사용자 저장소에 남는 글이라 내부 문서 번호를 붙이지 않는다. 이 머리글을 찾아 읽는 코드는 없다(줄 단위로만 비교한다)
  const text = Buffer.from(`${prefix}# jangseung이 만든 파일\n${missing.join('\n')}\n`);
  return native.workspaceAppendProjectFile(root, '.git/info/exclude', text, true).then(
    () => true,
    (error: Error) => {
      if (error.message === 'LINK') return false;
      throw new Error(`.git/info/exclude를 쓰지 못했습니다(${error.message})`);
    },
  );
}

/**
 * 세션 복사본에 b-studio가 만든 파일을 넣는다. 원본이 git 저장소면 세션은 커밋된 상태만 복제하므로, 추적에서 뺀 생성 파일이 빠진다.
 * 복사본에 없는 것만 넣고, 복사본 저장소의 무시 목록에도 넣어 세션 체크포인트·PR 커밋에 섞이지 않게 한다.
 * gitRoot는 복사본 저장소 폴더(모노레포 하위 폴더 프로젝트면 projectRoot의 상위).
 * 복사본의 내용은 커밋에서 오므로 넣을 자리나 그 상위 폴더가 밖을 가리키는 링크일 수 있다. gitRoot부터 조각마다 링크 없이 내려가 쓰고, 링크면 거절한다.
 * Rust 엔진의 `workdir_files.rs`와 같은 규칙이다
 */
export async function overlayGeneratedFiles(sourceRoot: string, projectRoot: string, gitRoot: string): Promise<string[]> {
  const candidates = [SPEC_FILE, GENERATED_COMPOSE, ...(await generatedDockerfiles(sourceRoot))];
  const prefix = path.relative(gitRoot, projectRoot).split(path.sep).join('/');
  const inRepo = (relative: string) => (prefix ? `${prefix}/${relative}` : relative);
  const copied: string[] = [];
  for (const relative of candidates) {
    const from = path.join(sourceRoot, relative);
    if (!(await exists(from)) || (await exists(path.join(projectRoot, relative)))) continue;
    const content = await readFile(from);
    await native.workspaceWriteProjectFile(gitRoot, inRepo(relative), content, true).catch((error: Error) => {
      if (error.message === 'LINK') {
        throw new StudioError(400, `${relative}을(를) 세션 폴더에 넣지 않았습니다. 커밋된 내용에서 그 자리나 상위 폴더가 링크입니다. 링크를 지우고 커밋한 뒤 다시 시작하세요`);
      }
      throw new Error(`${relative}을(를) 세션 폴더에 넣지 못했습니다(${error.message})`);
    });
    copied.push(relative);
  }
  if (copied.length > 0) await excludeFromGit(gitRoot, copied.map(inRepo));
  return copied;
}

/** 덧씌울 때 건너뛰는 폴더. 서비스 폴더가 아니고 크기만 큰 곳들이다 */
const SKIP_DIRS = new Set(['node_modules', 'build', 'dist', 'target', '.next', '.gradle', 'out', 'coverage']);

/**
 * 폴더 아래 두 단계까지의 Dockerfile.b-studio. project-detect가 서비스를 찾는 깊이(루트, 한 단계, apps/web·commerce/consumer-app 같은
 * 두 단계)와 같아야 한다. 깊이가 어긋나면 세션 복사본에 하위 서비스의 Dockerfile이 빠져 compose build가 실패한다(트러블슈팅 60)
 */
async function generatedDockerfiles(root: string, depth = 2, prefix = ''): Promise<string[]> {
  const found: string[] = [];
  if (await exists(path.join(root, prefix, GENERATED_DOCKERFILE))) found.push(prefix ? `${prefix}/${GENERATED_DOCKERFILE}` : GENERATED_DOCKERFILE);
  if (depth === 0) return found;
  const entries = await readdir(path.join(root, prefix), { withFileTypes: true }).catch(() => []);
  for (const entry of entries) {
    if (!entry.isDirectory() || entry.name.startsWith('.') || SKIP_DIRS.has(entry.name)) continue;
    found.push(...(await generatedDockerfiles(root, depth - 1, prefix ? `${prefix}/${entry.name}` : entry.name)));
  }
  return found;
}

/**
 * 지금 이 프로젝트 폴더에 있는 생성 파일(studio.yaml·compose.b-studio.yaml·Dockerfile.b-studio) 경로. CheckpointStore의
 * excludedFiles 제공자로 넘겨, 체크포인트가 git 추적에서 뺀(.git/info/exclude, ADR-067) 이 파일들도 되돌리기·복원에서
 * 그 시점 내용으로 맞출 수 있게 한다(도그푸딩 마찰 127, ADR-141). 디스크에 없는 후보는 뺀다 — 사용자가 직접 만든
 * studio.yaml을 쓰는 프로젝트도 이 후보에 들어가지만, CheckpointStore가 실제로 git이 무시하는 파일만 걸러 쓰므로
 * (평범하게 추적되는 파일이라) 아무 영향이 없다.
 */
export async function generatedFilePaths(projectRoot: string): Promise<string[]> {
  const candidates = [SPEC_FILE, GENERATED_COMPOSE, ...(await generatedDockerfiles(projectRoot))];
  const found: string[] = [];
  for (const file of candidates) if (await exists(path.join(projectRoot, file))) found.push(file);
  return found;
}

async function exists(file: string): Promise<boolean> {
  return stat(file).then(
    () => true,
    () => false,
  );
}
