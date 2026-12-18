import { decodeSchema, encodeSchema, native } from './native';
import { z } from 'zod';

const NAME = /^[a-z][a-z0-9-]*$/;
/** 컨테이너 안에서 값을 받을 환경 변수 이름 */
const ENV_NAME = /^[A-Z][A-Z0-9_]*$/;
/**
 * 사내 API 인증 시크릿이 쓸 수 없는 이름(#1018). 인증 시크릿은 edge 컨테이너 환경에 이 이름으로 들어가는데, edge는 샌드박스에서
 * 밖으로 나갈 수 있는 유일한 컨테이너라 그 환경의 이름은 b-studio가 정한 것만 쓰여야 한다. edge 설정(`EDGE_*`, edge.mjs),
 * Node 런타임(`NODE_*`), 동적 로더(`LD_*`·`DYLD_*`), 프로세스 기본값과 프록시 변수를 막는다. 거부 목록이라 넓게 맞춘다
 */
const RESERVED_EDGE_ENV = /^(EDGE_|NODE_|LD_|DYLD_)|^(PATH|HOME|HOSTNAME|SHELL|USER|PWD|TMPDIR|TZ|LANG|HTTP_PROXY|HTTPS_PROXY|ALL_PROXY|NO_PROXY|JAVA_TOOL_OPTIONS)$/;
/** 정책에서 샌드박스 서비스가 아닌 호출자: 에이전트 도구와 API 탐색기 (스튜디오 서버가 대신 부른다) */
export const STUDIO_CALLER = 'studio';

/**
 * 서비스 안의 경로. `//host/...`는 `new URL(path, base)`에서 다른 호스트를 가리키게 되므로 거부한다
 */
const SERVICE_PATH = z.string().regex(/^\/(?!\/)/, '"/"로 시작하고 "//"로 시작하지 않는 경로여야 합니다');

/**
 * `ready.path`: HTTP 확인의 요청 줄에 들어가는 경로. `new URL(path, base)`는 `\`를 `/`로 읽고 탭·줄바꿈을 지워, `/\\example.com/`이나 `/<탭>/example.com/`이
 * "/"로 시작하고 "//"로 시작하지 않는 검사를 통과한 뒤 다른 호스트로 풀렸다(트러블슈팅 192). 지금의 확인은 호스트를 127.0.0.1로 고정하고 경로를 요청 줄에만 쓰지만,
 * 쓰는 쪽과 다르게 읽히는 글자는 처음부터 받지 않는다. 역슬래시와 제어 문자(탭·줄바꿈 포함)만 거부한다 — 비ASCII·공백은 퍼센트 인코딩돼 요청 줄에 들어간다.
 * 다른 SERVICE_PATH 자리(contracts 경로 등)는 이 확인에 쓰지 않으므로 바꾸지 않는다
 */
const READY_PATH = SERVICE_PATH.refine((value) => !/[\\\u0000-\u001f\u007f]/.test(value), '역슬래시와 제어 문자(탭·줄바꿈 포함)는 쓸 수 없습니다. 퍼센트 인코딩해서 적으세요');

/**
 * apt(Debian·Ubuntu)·apk(Alpine) 패키지 이름(도그푸딩 마찰 113). 셸을 거치지 않더라도 생성한 Dockerfile의
 * RUN 줄에 그대로 들어가므로 셸 메타문자가 들어갈 수 없게 좁게 허용한다. 영문 소문자·숫자로 시작하고
 * 그 뒤로 영문 소문자·숫자·`.`·`+`·`-`만 받는다(두 계열의 실제 패키지 이름 관례를 함께 만족한다)
 */
export const SYSTEM_PACKAGE_NAME = /^[a-z0-9][a-z0-9.+-]{0,63}$/;
const MAX_SYSTEM_PACKAGES = 20;

/**
 * `ready.timeoutSeconds`의 최댓값(초). 최댓값이 없으면 준비되지 않는 서비스를 매초 확인하며 사실상 끝나지 않는다(#1545).
 * 검증은 Rust 스키마(`crates/jangseung-guard/src/spec_schema/project.rs`의 `READY_TIMEOUT_MAX_SECONDS`)가 한다(아래 `useRust`). 여기 `.max()`는 타입·문서용으로 같은 값을 적는다. 실행 시점에도 같은 값으로 자른다(`readyTimeoutMs`)
 */
export const READY_TIMEOUT_MAX_SECONDS = 3_600;

/** 서비스가 요청을 받을 준비가 됐는지 HTTP로 확인하는 방법 */
export const HttpProbeSchema = z.object({
  path: READY_PATH,
  expectStatus: z.number().int().min(100).max(599).default(200),
  /** 첫 기동은 의존성 다운로드 때문에 오래 걸릴 수 있다 (Gradle 등) */
  timeoutSeconds: z.number().int().positive().max(READY_TIMEOUT_MAX_SECONDS).optional(),
});

export const PreviewKindSchema = z.enum(['browser', 'openapi', 'logs']);
const HTTP_METHODS = ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE'] as const;
export const HttpMethodSchema = z.enum(HTTP_METHODS);

/** 서비스 폴더 안의 상대 경로 */
const RELATIVE_PATH = z
  .string()
  .min(1)
  .refine((value) => !/^([a-zA-Z]:)?[\\/]/.test(value) && !value.split(/[\\/]/).includes('..'), '서비스 폴더 안의 상대 경로여야 합니다');

/**
 * 프로젝트 루트 기준 상대 경로(지금은 includes만 쓴다). 서비스 폴더 밖(형제 폴더 등)도 가리킬 수 있다.
 * RELATIVE_PATH보다 글자를 더 좁게 받는다: `packages/agent/src/test-run.ts`의 테스트 보고서 수거가 이 값을
 * (스키마를 거친 뒤에도 한 번 더 작은따옴표로 감싸지만) 결국 `sh -c` 문자열에 넣는다 — 세션 중 에이전트가
 * studio.yaml을 직접 고칠 수 있으므로, 공백·세미콜론·백틱·`$()` 같은 셸 메타문자가 들어간 값이 여기를 통과하면
 * 서비스 컨테이너에서 임의 명령을 실행하는 통로가 된다(보안 검토, 다그푸딩 마찰 135). 영문·숫자·.·_·-와 /만
 * 허용한다 — 실제 폴더 이름 관례를 벗어나지 않으면서 셸 메타문자는 전부 막는다
 */
const PROJECT_RELATIVE_PATH = z
  .string()
  .min(1)
  .regex(/^[A-Za-z0-9._-]+(\/[A-Za-z0-9._-]+)*$/, '영문·숫자·.·_·-와 /만 쓰는 프로젝트 루트 기준 상대 경로여야 합니다(공백·셸 메타문자는 받지 않습니다)')
  .refine((value) => !value.split('/').includes('..'), '".."은 쓸 수 없습니다');

const MAX_INCLUDES = 20;

/**
 * 입력 파일 내용이 같으면 다른 세션의 결과를 재사용할 수 있는 볼륨 (의존성 설치 결과, 빌드 도구 캐시).
 * 스냅샷은 출발점일 뿐이고 서비스의 설치 단계는 그대로 돌아 내용을 확인한다.
 */
export const SnapshotSchema = z.object({
  /** compose.yaml의 volumes에 선언한 샌드박스 전용 볼륨 이름 */
  volume: z.string().regex(/^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/),
  /** 이 파일들의 내용이 스냅샷의 키가 된다 (서비스 폴더 기준) */
  key: z.array(RELATIVE_PATH).min(1),
});

/**
 * 문서(contract.extract)의 GET 연산으로 만든 속성 시험(알림 전용, ADR-240). 기본 꺼짐. 통과·실패 판정을 바꾸지 않는다.
 * 상한(연산 수·요청 수·시간) 중 하나에 걸리면 멈추고 "끝까지 보지 못함"을 알림에 적는다. 기본값은 Rust(`openapi_property.rs`)가 채운다
 */
export const PropertyChecksSchema = z.object({
  enabled: z.boolean(),
  maxOperations: z.number().int().min(1).max(100).optional(),
  maxRequests: z.number().int().min(1).max(500).optional(),
  timeoutMs: z.number().int().min(1000).max(300000).optional(),
  seed: z.number().int().min(0).max(4294967295).optional(),
});

/** 스튜디오가 코드를 만들고 샌드박스에서 실행하는 서비스 */
export const ManagedServiceSchema = z.object({
  source: z.literal('managed'),
  template: z.string().min(1),
  /** 서비스 코드 위치 (프로젝트 루트 기준) */
  path: z.string().min(1),
  /** 컨테이너 안에서 서비스가 듣는 포트 */
  port: z.number().int().min(1).max(65535),
  preview: PreviewKindSchema,
  ready: HttpProbeSchema.optional(),
  /** 실행 중인 서버에서 OpenAPI 문서를 뽑아낼 경로 (코드 우선 방식) */
  contract: z.object({ extract: SERVICE_PATH, propertyChecks: PropertyChecksSchema.optional() }).optional(),
  snapshots: z.array(SnapshotSchema).optional(),
  /**
   * 생성 Dockerfile(Dockerfile.b-studio)이 빌드 때 설치할 OS 패키지(도그푸딩 마찰 113). 예: `[ffmpeg]`.
   * 샌드박스는 실행 중에는 egress 허용 목록 밖의 호스트(deb.debian.org 등)를 막으므로, 런타임 `apt-get`은
   * 항상 403으로 실패한다 — 이 필드로 선언하면 "생성 파일 다시 만들기"(ADR-101)나 세션 재시작이
   * Dockerfile.b-studio의 `FROM` 줄 바로 뒤에 설치 명령을 넣는다(`@jangseung/spec`의 `applySystemPackages`).
   * 베이스 이미지가 apt(Debian·Ubuntu)·apk(Alpine) 계열이 아니면 그 자리에서 오류를 낸다(조용히 무시하지 않는다).
   * 이름은 셸 메타문자를 막는 SYSTEM_PACKAGE_NAME만 받는다
   */
  systemPackages: z.array(z.string().regex(SYSTEM_PACKAGE_NAME, 'apt·apk 패키지 이름(영문 소문자·숫자로 시작, 그 뒤 영문 소문자·숫자·.·+·-)이어야 합니다')).max(MAX_SYSTEM_PACKAGES, `systemPackages는 최대 ${MAX_SYSTEM_PACKAGES}개까지 쓸 수 있습니다`).optional(),
  /**
   * 이 서비스 폴더(`path`) 밖에 있지만 같은 빌드·배포 산출물에 포함되는 경로(도그푸딩 마찰 119, ADR-139). 예:
   * Gradle 멀티 모듈 `include(':media')`가 `projectDir`를 서비스 폴더 밖 형제 폴더(`../media`)로 돌리는 경우 —
   * 같은 jar로 배포되고 `./gradlew -p commerce test`가 그 모듈 테스트도 함께 돌리지만, `path`만 보면 그 폴더 밖
   * 파일이 "재시작으로 확인하지 못한 파일"로 잘못 분류된다. `servicesForFiles`(재시작 대상 판정, 게이트 재확인,
   * restart_service 전 동기화, coverage-gap 경고가 모두 이 함수 하나를 쓴다, `packages/agent/src/services.ts`)가
   * `path`와 똑같이 취급한다. 프로젝트 루트 기준 상대 경로만 받고, 두 서비스가 같은 경로를 선언하면(공유 라이브러리
   * 폴더 등) 그 경로가 바뀌었을 때 둘 다 영향을 받는 서비스로 본다(재시작을 덜 하는 쪽보다 더 하는 쪽이 안전하다)
   */
  includes: z.array(PROJECT_RELATIVE_PATH).max(MAX_INCLUDES, `includes는 최대 ${MAX_INCLUDES}개까지 쓸 수 있습니다`).optional(),
});

/** `/api/users/*`: `*`는 한 경로 구간, `**`는 여러 구간 */
const PATH_PATTERN = z.string().regex(/^\/\S*$/, '"/"로 시작하고 공백이 없는 경로 패턴이어야 합니다');

/** 외부 접속 허용 호스트. IP는 이름으로 판단할 수 없으므로 받지 않는다 */
const EGRESS_HOST = z
  .string()
  .regex(/^(\*\.)?([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$/i, 'example.com이나 *.example.com 같은 호스트 이름이어야 합니다');

export const PolicyRuleSchema = z.object({
  /** 부를 수 있는 쪽: compose 서비스 이름이나 studio(에이전트 도구·API 탐색기) */
  callers: z.array(z.string().regex(NAME)).min(1),
  methods: z.array(HttpMethodSchema).min(1),
  paths: z.array(PATH_PATTERN).min(1).default(['/**']),
});

export const EgressRuleSchema = z.union([
  EGRESS_HOST,
  z.object({
    host: EGRESS_HOST,
    methods: z.array(HttpMethodSchema).min(1).default(['GET', 'HEAD']),
    paths: z.array(PATH_PATTERN).min(1).default(['/**']),
  }),
]);

/** 등록한 API를 샌드박스에서 부를 때 edge가 적용하는 정책 */
export const ExternalPolicySchema = z.object({
  /** 적지 않으면 모든 호출자에게 GET·HEAD만 허용한다. 적으면 적은 규칙만 허용한다 */
  allow: z.array(PolicyRuleSchema).optional(),
  /** 응답 JSON에서 값을 가릴 필드 이름 (대소문자 무시, 어느 깊이든) */
  mask: z.array(z.string().min(1)).default([]),
  /**
   * 필드 이름이 아니라 값의 형태로 가린다. 자유 텍스트(메모, 설명) 안에 든 개인정보를 위해서다.
   * studio.yaml은 에이전트가 고칠 수 있는 파일이므로 임의 정규식은 받지 않고 정해 둔 이름만 받는다
   */
  maskPatterns: z.array(z.enum(['phone', 'email', 'residentNumber', 'card'])).default([]),
  /** edge가 요청에 붙이는 인증 헤더. 값은 secrets에 선언한 시크릿이며 샌드박스 서비스에는 들어가지 않는다 */
  auth: z
    .object({
      header: z.string().regex(/^[A-Za-z0-9-]+$/, 'HTTP 헤더 이름이어야 합니다'),
      secret: z
        .string()
        .regex(ENV_NAME)
        .refine((name) => !RESERVED_EDGE_ENV.test(name), { error: (issue) => `'${String(issue.input)}'은(는) edge 프록시가 쓰는 환경 변수 이름과 겹칩니다. 다른 이름을 쓰세요` }),
      prefix: z.string().default(''),
    })
    .optional(),
});

/** 이미 운영 중인 API를 등록만 하는 서비스 (TOI 방식). 샌드박스에서는 edge의 정책 프록시로만 부른다 */
export const ExternalServiceSchema = z.object({
  source: z.literal('external'),
  baseUrl: z
    .url()
    .refine((value) => /^https?:\/\//.test(value), 'http나 https 주소여야 합니다')
    // studio.yaml은 저장소에 커밋되므로 자격 증명은 policy.auth와 secrets로만 받는다
    .refine((value) => URL.canParse(value) && !new URL(value).username && !new URL(value).password, '주소에 자격 증명을 넣지 말고 policy.auth와 secrets를 쓰세요'),
  preview: PreviewKindSchema.exclude(['browser']).default('openapi'),
  contract: z.object({ url: z.url() }).optional(),
  // 기본값은 다시 파싱되지 않으므로 모든 필드를 적는다
  policy: ExternalPolicySchema.default({ mask: [], maskPatterns: [] }),
});

export const ServiceSchema = z.discriminatedUnion('source', [ManagedServiceSchema, ExternalServiceSchema]);

/** 컨테이너 한도. memory는 docker 표기(512m, 1.5g), cpus는 CPU 개수 */
export const ResourceLimitSchema = z
  .object({
    memory: z
      .string()
      .regex(/^\d+(\.\d+)?[kmg]$/i, '512m, 1.5g 같은 docker 메모리 표기여야 합니다')
      .optional(),
    cpus: z.number().positive().max(64).optional(),
  })
  .refine((limit) => limit.memory !== undefined || limit.cpus !== undefined, 'memory나 cpus 중 하나는 적어야 합니다');

/** SQL 식별자. 셸을 거치지 않더라도 SQL 문에 들어가므로 좁게 허용한다 */
const SQL_IDENTIFIER = z.string().regex(/^[A-Za-z_][A-Za-z0-9_]{0,62}$/, 'SQL 식별자(영문, 숫자, 밑줄)여야 합니다');

/**
 * 샌드박스와 함께 뜨는 개발용 데이터베이스. 체크포인트마다 상태를 저장해,
 * 파일을 되돌릴 때 스키마와 데이터도 같은 시점으로 되돌린다.
 */
export const DatabaseSchema = z.object({
  engine: z.literal('postgres'),
  database: SQL_IDENTIFIER,
  /** 데이터베이스를 지우고 다시 만들 권한이 있어야 한다 */
  user: SQL_IDENTIFIER,
});

/**
 * 샌드박스 서비스에 넣을 시크릿. 값은 프로젝트가 아니라 스튜디오 서버의 환경 변수나 시크릿 파일에서 읽고,
 * 샌드박스에서 나오는 로그·명령 출력·응답에서는 가린다.
 */
export const SecretSchema = z.object({
  /** 이 값을 같은 이름의 환경 변수로 받을 compose 서비스. 외부 API 인증에만 쓰는 시크릿은 비워 둔다 */
  services: z.array(z.string().regex(NAME)).default([]),
  description: z.string().optional(),
});

/** 지운 운영 배포 설정. 조용히 무시하지 않고 이 항목을 지우라고 거절한다(ADR-221) */
const RemovedDeploySchema = z.unknown().superRefine((_, ctx) => {
  ctx.addIssue({ code: 'custom', message: '`deploy`는 더는 지원하지 않습니다. 이 항목을 지우세요' });
});

/**
 * 지운 배포 조건 설정. 운영 배포를 지운 뒤 아무 일도 하지 않으므로 조용히 받지 않고 거절한다(ADR-221).
 * 타입은 옛 꼴로 둔다: 고치지 않는 옛 기준값(`*-legacy.ts`)이 이 필드를 타입으로 읽는다. 값은 파싱을 통과하지 못하므로 실제로 들어오지 않는다
 */
const RemovedReleaseRequiresSchema = (
  z.unknown().superRefine((_, ctx) => {
    ctx.addIssue({ code: 'custom', message: '`workflow.releaseRequires`는 더는 지원하지 않습니다. 이 항목을 지우세요' });
  }) as unknown as z.ZodType<z.infer<typeof WorkflowStageSchema>[]>
);

/** 에이전트가 작업을 끝냈다고 주장해도 스튜디오가 순서대로 확인할 개발 단계 */
export const WorkflowStageSchema = z.enum([
  'plan',
  'implement',
  'run',
  'browser_check',
  'contract_check',
  'test',
  'concurrency_check',
  'load_check',
  'review',
  'checkpoint',
]);

/** test 단계에서 플랫폼이 서비스 컨테이너 안에서 직접 실행하는 명령. 종료 코드 0이어야 통과 */
export const WorkflowTestSchema = z.object({
  name: z.string().regex(NAME),
  service: z.string().regex(NAME),
  command: z.array(z.string().min(1)).min(1),
  /** 불안정한 테스트를 몇 번까지 다시 돌릴지. 재시도 횟수는 결과에 남는다 */
  maxAttempts: z.number().int().min(1).max(3).default(1),
});

/** 인증 정보를 담는 헤더. studio.yaml은 저장소에 커밋되므로 값(비밀 값)을 여기 적을 수 없다 */
const CREDENTIAL_HEADERS = new Set(['authorization', 'proxy-authorization', 'cookie', 'set-cookie', 'x-api-key']);
const HEADER_NAME = /^[A-Za-z0-9-]+$/;
const MAX_CONCURRENCY_CHECKS = 10;
const MAX_CONCURRENCY_HEADERS = 5;
const MAX_CONCURRENCY_BODY = 8 * 1024;

/**
 * 같은 요청을 동시에 여러 번 보낸 뒤 결과가 기대대로인지 확인한다. 최소 하나는 적어야 한다.
 * 값이 어긋나면 게이트가 실패로 알리되, 원인을 추정하지 않고 숫자만 남긴다.
 */
export const ConcurrencyExpectSchema = z
  .object({
    /** 성공(2xx) 건수. exactly와 atMost 중 최소 하나를 적는다 */
    successCount: z
      .object({
        exactly: z.number().int().min(0).optional(),
        atMost: z.number().int().min(0).optional(),
      })
      .refine((value) => value.exactly !== undefined || value.atMost !== undefined, 'successCount에는 exactly나 atMost 중 하나가 필요합니다')
      .optional(),
    /** 모든 응답의 상태 코드가 이 목록 안에 있어야 한다 */
    allStatusIn: z.array(z.number().int().min(100).max(599)).min(1).optional(),
    /** 동시 요청 뒤 서비스 상태가 기대대로인지 GET으로 확인한다 */
    then: z
      .object({
        method: z.literal('GET'),
        path: SERVICE_PATH,
        /** 응답 JSON에서 꺼낼 값. 예: `$.stock` */
        jsonPath: z.string().min(1),
        /** jsonPath 값이 이것과 같아야 통과 */
        equals: z.union([z.number(), z.string()]),
      })
      .optional(),
  })
  .refine(
    (value) => value.successCount !== undefined || value.allStatusIn !== undefined || value.then !== undefined,
    'expect에는 successCount·allStatusIn·then 중 하나가 필요합니다',
  );

/**
 * 같은 요청 N개를 동시에 보내 정합성(정확히 1건 성공, 합계 일치)을 확인하는 선언적 검사.
 * DB 격리 수준과 타이밍에 따라 결과가 흔들릴 수 있어 임계값은 넉넉히 잡는다. 한 번 실패를 재시도로 덮지 않는다(재시도하면 경합이 숨는다).
 */
export const WorkflowConcurrencyCheckSchema = z.object({
  name: z.string().regex(NAME),
  service: z.string().regex(NAME),
  method: z.enum(['POST', 'PUT', 'PATCH', 'DELETE', 'GET']),
  path: SERVICE_PATH,
  /** JSON 문자열. GET에는 보내지 않는다 */
  body: z.string().max(MAX_CONCURRENCY_BODY, `body는 ${MAX_CONCURRENCY_BODY}자 이하여야 합니다`).optional(),
  headers: z
    .record(z.string().regex(HEADER_NAME, 'HTTP 헤더 이름이어야 합니다'), z.string().min(1))
    .refine((headers) => Object.keys(headers).length <= MAX_CONCURRENCY_HEADERS, `headers는 최대 ${MAX_CONCURRENCY_HEADERS}개까지 쓸 수 있습니다`)
    .refine(
      (headers) => Object.keys(headers).every((name) => !CREDENTIAL_HEADERS.has(name.toLowerCase())),
      '비밀 값을 담는 인증 헤더는 쓸 수 없습니다. 인증이 필요하면 서비스가 secrets의 환경 변수를 읽게 하세요',
    )
    .optional(),
  /** 동시에 보낼 요청 수 */
  concurrent: z.number().int().min(2).max(20),
  expect: ConcurrencyExpectSchema,
});

const MAX_LOAD_CHECKS = 5;
/** 부하 확인 한 번에 보낼 수 있는 동시 요청 수와 전체 요청 수의 상한. 로컬 기계 하나에서 재는 것이라 넉넉히 두지 않는다 */
export const MAX_LOAD_CONCURRENT = 1000;
export const MAX_LOAD_REQUESTS = 10_000;

/**
 * 부하 확인의 기대. 응답 시간 기준(p50Ms·p95Ms·p99Ms·maxMs) 중 최소 하나는 적어야 한다.
 * 응답을 받지 못한 요청(연결 실패, 제한 시간 초과)이 하나라도 있으면 기준과 상관없이 실패다 — 느린 요청이 표본에서 빠져 통과하는 일을 막는다.
 */
export const LoadExpectSchema = z
  .object({
    /** 응답 시간 기준(ms). 이 값 이하여야 통과한다 */
    p50Ms: z.number().positive().optional(),
    p95Ms: z.number().positive().optional(),
    p99Ms: z.number().positive().optional(),
    maxMs: z.number().positive().optional(),
    /** 응답 시간을 이 상태 코드의 응답만으로 낸다. 예: 거절 응답(409)만의 p95. 생략하면 받은 응답 전부로 낸다 */
    latencyOf: z.array(z.number().int().min(100).max(599)).min(1).optional(),
    /** 성공(2xx) 건수. exactly와 atMost 중 최소 하나를 적는다 */
    successCount: z
      .object({
        exactly: z.number().int().min(0).optional(),
        atMost: z.number().int().min(0).optional(),
      })
      .refine((value) => value.exactly !== undefined || value.atMost !== undefined, 'successCount에는 exactly나 atMost 중 하나가 필요합니다')
      .optional(),
    /** 모든 응답의 상태 코드가 이 목록 안에 있어야 한다 */
    allStatusIn: z.array(z.number().int().min(100).max(599)).min(1).optional(),
  })
  .refine(
    (value) => value.p50Ms !== undefined || value.p95Ms !== undefined || value.p99Ms !== undefined || value.maxMs !== undefined,
    'expect에는 응답 시간 기준(p50Ms·p95Ms·p99Ms·maxMs) 중 하나가 필요합니다. 건수만 볼 것이면 concurrencyChecks를 쓰세요',
  );

/**
 * 같은 요청을 동시에 많이 보내 응답 시간을 재는 선언적 검사.
 * 호스트가 아니라 샌드박스 네트워크 안의 일회용 컨테이너에서 보낸다 — 호스트에서 공개 포트로 보내면 그 통로의 지연이 섞이고,
 * 통로가 끊기면 도커 연결 전체가 끊긴다(트러블슈팅 128). 로컬 기계에서 잰 값이라 운영 성능을 뜻하지 않는다.
 */
export const WorkflowLoadCheckSchema = z
  .object({
    name: z.string().regex(NAME),
    service: z.string().regex(NAME),
    method: z.enum(['POST', 'PUT', 'PATCH', 'DELETE', 'GET']),
    /** `{{seq}}`(요청 번호)와 `{{uuid}}`(요청마다 새 값)를 쓸 수 있다. headers 값과 body에서도 같다 */
    path: SERVICE_PATH,
    /** JSON 문자열. GET에는 보내지 않는다 */
    body: z.string().max(MAX_CONCURRENCY_BODY, `body는 ${MAX_CONCURRENCY_BODY}자 이하여야 합니다`).optional(),
    headers: z
      .record(z.string().regex(HEADER_NAME, 'HTTP 헤더 이름이어야 합니다'), z.string().min(1))
      .refine((headers) => Object.keys(headers).length <= MAX_CONCURRENCY_HEADERS, `headers는 최대 ${MAX_CONCURRENCY_HEADERS}개까지 쓸 수 있습니다`)
      .refine(
        (headers) => Object.keys(headers).every((name) => !CREDENTIAL_HEADERS.has(name.toLowerCase())),
        '비밀 값을 담는 인증 헤더는 쓸 수 없습니다. 인증이 필요하면 서비스가 secrets의 환경 변수를 읽게 하세요',
      )
      // 줄바꿈이 들어가면 다른 헤더를 끼워 넣을 수 있다. 그 밖의 제어 문자·비ASCII 문자는 러너가 요청을 만들지 못한다
      .refine((headers) => Object.values(headers).every((value) => /^[\x20-\x7e]+$/.test(value)), 'headers 값에는 줄바꿈·제어 문자·비ASCII 문자를 쓸 수 없습니다')
      .optional(),
    /** 동시에 열어 둘 연결 수. 연결마다 앞 요청의 응답을 받은 뒤 다음 요청을 보낸다 */
    concurrent: z.number().int().min(1).max(MAX_LOAD_CONCURRENT),
    /** 재는 요청의 전체 건수. 생략하면 concurrent와 같다(연결마다 한 건) */
    requests: z.number().int().min(1).max(MAX_LOAD_REQUESTS).optional(),
    /** 재기 전에 보내는 준비 요청 수. 응답 시간에 넣지 않는다. 상태를 바꾸는 요청이면 준비 요청도 상태를 바꾼다는 점에 주의한다 */
    warmup: z.number().int().min(0).max(1000).default(0),
    expect: LoadExpectSchema,
  })
  .superRefine((check, ctx) => {
    if (check.requests !== undefined && check.requests < check.concurrent) {
      ctx.addIssue({ code: 'custom', path: ['requests'], message: 'requests는 concurrent 이상이어야 합니다' });
    }
    // 공백·줄바꿈·비ASCII 문자가 든 경로는 요청 줄을 깨뜨린다. 한글 같은 값은 퍼센트 인코딩해서 적는다
    if (!/^[\x21-\x7e]+$/.test(check.path)) ctx.addIssue({ code: 'custom', path: ['path'], message: 'path에는 공백·줄바꿈·비ASCII 문자를 쓸 수 없습니다(퍼센트 인코딩해서 적으세요)' });
  });

/**
 * browser_check의 browser 모드에서 페이지를 연 뒤 순서대로 실행할 동작 하나.
 * 화면 확인이 코드 실행 경로가 되지 않도록 정해 둔 네 동작만 받고, 각 단계는 정확히 하나의 동작을 가져야 한다.
 */
export const WorkflowPageStepSchema = z
  .object({
    /** Playwright 선택자. 클릭한다 */
    click: z.string().min(1).optional(),
    /** Playwright 선택자를 입력칸에 채운다 */
    fill: z.object({ selector: z.string().min(1), text: z.string() }).optional(),
    /** 키보드를 누른다 (예: Enter) */
    press: z.string().min(1).optional(),
    /** Playwright 선택자가 나타날 때까지 기다린다 */
    waitFor: z.string().min(1).optional(),
  })
  .superRefine((step, ctx) => {
    const actions = [step.click, step.fill, step.press, step.waitFor].filter((value) => value !== undefined);
    if (actions.length !== 1) {
      ctx.addIssue({ code: 'custom', message: '단계에는 click, fill, press, waitFor 중 정확히 하나를 적어야 합니다' });
    }
  });

const PAGE_STEPS_MAX = 10;
/** 기대 문구 묶음은 최대 5개까지. 많아지면 무엇을 확인하는지 읽기 어려워진다 */
const PAGE_EXPECT_ANY_MAX = 5;

/** browser 모드에서 자주 쓰는 창 크기. 이름으로 적으면 이 값으로 편다 */
const VIEWPORT_PRESETS: Record<'mobile' | 'tablet' | 'desktop', { width: number; height: number }> = {
  mobile: { width: 375, height: 812 },
  tablet: { width: 768, height: 1024 },
  desktop: { width: 1280, height: 800 },
};

/** 크기 객체나 mobile·tablet·desktop 이름을 받아 파싱 뒤에는 항상 { width, height }로 맞춘다 */
const ViewportSchema = z
  .union([
    z.enum(['mobile', 'tablet', 'desktop']),
    z.object({ width: z.number().int().min(240).max(3840), height: z.number().int().min(240).max(3840) }),
  ])
  .transform((value): { width: number; height: number } => (typeof value === 'string' ? VIEWPORT_PRESETS[value] : value));

/**
 * api 응답에서 값을 꺼내 그 값이 화면 글자에 있는지 확인하는 설정.
 * 사람이 값을 미리 알 필요 없이(expectText와 달리) api가 실제로 돌려준 값을 화면에서 찾는다
 */
export const WorkflowPageExpectFromApiSchema = z.object({
  /** 값을 꺼낼 api 서비스. 모호함을 없애려고 생략을 허용하지 않고 반드시 적는다 */
  service: z.string().regex(NAME),
  /** 값을 꺼낼 api의 경로. 페이지 경로가 아니라 확인할 api 경로다 */
  path: SERVICE_PATH,
  /**
   * 응답 JSON에서 꺼낼 값. 게이트의 `readJsonPath`와 같은 문법으로 `$.a.b`, `$[0].a`, `$.items[0].qty` 정도만 지원한다.
   * 문자열·숫자만 화면 글자와 비교할 수 있고, 객체·배열이나 빈 문자열을 가리키면 확인 설정 오류로 실패한다
   */
  jsonPath: z.string().min(1),
});

/**
 * browser_check 단계에서 재시작한 서비스의 화면을 확인한다.
 * http는 응답 상태와 본문 문구만 보고, browser는 헤드리스 Chromium으로 렌더링해 스크립트 예외·console.error·가로 넘침까지 본다
 */
export const WorkflowPageCheckSchema = z
  .object({
    service: z.string().regex(NAME),
    path: SERVICE_PATH,
    mode: z.enum(['http', 'browser']).default('http'),
    expectStatus: z.number().int().min(100).max(599).default(200),
    /** http는 응답 본문, browser는 렌더링된 화면 텍스트에 들어 있어야 하는 문구. browser에서는 단계를 모두 마친 뒤의 화면을 본다 */
    expectText: z.string().min(1).optional(),
    /**
     * 하나라도 들어 있으면 통과하는 문구 목록(1~5개). 같은 값의 표기가 갈릴 때(예: 45000과 45,000) 쓴다.
     * expectText와 같은 자리에서 확인한다
     */
    expectAnyText: z.array(z.string().min(1)).min(1).max(PAGE_EXPECT_ANY_MAX, `expectAnyText는 최대 ${PAGE_EXPECT_ANY_MAX}개까지 쓸 수 있습니다`).optional(),
    /**
     * 모두 들어 있어야 통과하는 문구 목록(1~5개). 한 화면에 여러 값이 함께 보여야 할 때 쓴다(예: 샘플 주문 세 건의 고객 이름).
     * expectText와 같은 자리에서 확인한다
     */
    expectAllText: z.array(z.string().min(1)).min(1).max(PAGE_EXPECT_ANY_MAX, `expectAllText는 최대 ${PAGE_EXPECT_ANY_MAX}개까지 쓸 수 있습니다`).optional(),
    /**
     * api를 불러 jsonPath 값(문자열·숫자)을 꺼내, 그 값이 화면 글자에 있는지 확인한다. http·browser 모드 모두에서 쓴다.
     * 화면이 다른 필드 이름·모양을 읽고 있는 불일치를 사람이 값을 미리 몰라도 잡는다
     */
    expectFromApi: WorkflowPageExpectFromApiSchema.optional(),
    /**
     * browser 전용(ADR-161). 이 글자들이 첫 화면(steps를 마친 뒤 창 크기 그대로, 스크롤 없이)에 온전히 보여야 통과한다(1~5개).
     * 글자를 담은 가장 안쪽 요소가 렌더링돼 있고, 창 안에 들어 있고, 안쪽 스크롤 영역에 잘리지 않아야 보인다고 본다.
     * expectText는 DOM에 글자가 있기만 하면 통과해서, 잘려 안 보이는 버튼을 잡지 못한다
     */
    expectInViewport: z.array(z.string().min(1)).min(1).max(PAGE_EXPECT_ANY_MAX, `expectInViewport는 최대 ${PAGE_EXPECT_ANY_MAX}개까지 쓸 수 있습니다`).optional(),
    /** browser 전용. 페이지를 연 뒤 순서대로 실행할 상호작용. 정해 둔 네 동작만 받는다 */
    steps: z.array(WorkflowPageStepSchema).max(PAGE_STEPS_MAX, `단계는 최대 ${PAGE_STEPS_MAX}개까지 쓸 수 있습니다`).optional(),
    /** browser 전용. 모바일 화면처럼 창 크기를 정해 확인한다. mobile·tablet·desktop 이름이나 { width, height }를 받는다 */
    viewport: ViewportSchema.optional(),
    /**
     * browser 전용. 기본은 console.error, 실패한 요청(4xx·5xx·연결 실패, 자동 favicon 제외),
     * `<video>`·`<audio>`·`<img>`의 로드·재생 실패(트러블슈팅 83) 중 하나라도 있으면 실패
     */
    allowConsoleErrors: z.boolean().default(false),
    /** browser 전용. 문서가 창보다 넓어 가로 스크롤이 생기면 실패 */
    noHorizontalScroll: z.boolean().default(false),
    /** browser 전용. 워밍업 뒤 첫 이동의 load까지 이 시간(ms)을 넘으면 실패. 재지 못해도 통과로 보지 않는다 */
    maxLoadMs: z.number().int().positive().optional(),
    /**
     * browser 전용(ADR-078). 기본(생략·false)은 네트워크가 잠잠해진 뒤 렌더링된 글자가 "Loading…"·"로딩 중"·"불러오는 중" 같은
     * 로딩 문구뿐이거나(스켈레톤이라 글자가 거의 없으면서 콘솔 오류·실패한 요청이 있으면) 실패로 본다.
     * 의도적으로 로딩 상태를 오래 보여주는 화면(진행률 표시 등)에서만 true로 꺼 둔다
     */
    allowLoadingPlaceholder: z.boolean().optional(),
    /**
     * browser 전용(fix/frontend-backend-url, ADR-095). 헤드리스 브라우저를 띄울 수 없으면(BrowserUnavailableError)
     * 화면을 열어 보는 대신 이 서비스·경로로 평범한 HTTP 요청을 한 번 보낸다. 응답을 받으면(상태 코드와 무관하게) 주소가
     * 살아 있다는 뜻이라 통과시키되 참고 문구를 남기고, 연결 자체가 안 되면 실패로 본다. 없으면(기본) ADR-050대로
     * 브라우저를 못 띄우면 그대로 실패한다 — 사람이 직접 적은 pageChecks는 이 결정을 그대로 둔다
     */
    fallbackProbe: z.object({ service: z.string().regex(NAME), path: SERVICE_PATH }).optional(),
  })
  .superRefine((check, ctx) => {
    if (check.mode === 'browser') return;
    // http 모드에서 무시되는 옵션을 받으면 검사한 것처럼 보이기만 한다
    if (check.steps) ctx.addIssue({ code: 'custom', path: ['steps'], message: 'steps는 mode: browser에서만 쓸 수 있습니다' });
    if (check.viewport) ctx.addIssue({ code: 'custom', path: ['viewport'], message: 'viewport는 mode: browser에서만 쓸 수 있습니다' });
    if (check.expectInViewport) ctx.addIssue({ code: 'custom', path: ['expectInViewport'], message: 'expectInViewport는 mode: browser에서만 쓸 수 있습니다' });
    if (check.noHorizontalScroll) ctx.addIssue({ code: 'custom', path: ['noHorizontalScroll'], message: 'noHorizontalScroll은 mode: browser에서만 쓸 수 있습니다' });
    if (check.allowConsoleErrors) ctx.addIssue({ code: 'custom', path: ['allowConsoleErrors'], message: 'allowConsoleErrors는 mode: browser에서만 쓸 수 있습니다' });
    if (check.maxLoadMs !== undefined) ctx.addIssue({ code: 'custom', path: ['maxLoadMs'], message: 'maxLoadMs는 mode: browser에서만 쓸 수 있습니다' });
    if (check.allowLoadingPlaceholder !== undefined) {
      ctx.addIssue({ code: 'custom', path: ['allowLoadingPlaceholder'], message: 'allowLoadingPlaceholder는 mode: browser에서만 쓸 수 있습니다' });
    }
    if (check.fallbackProbe) ctx.addIssue({ code: 'custom', path: ['fallbackProbe'], message: 'fallbackProbe는 mode: browser에서만 쓸 수 있습니다' });
  });

/** 자동 페이지 확인이 한 번에 열어 보는 페이지 수. 기본 5, 상한 10 */
export const AUTO_PAGE_DEFAULT = 5;
export const AUTO_PAGE_MAX = 10;
/** 동적 세그먼트에 넣는 값과 세그먼트 이름. 경로 조각으로 안전한 문자만 받는다. 게이트가 api에서 뽑은 id 값을 같은 규칙으로 검증할 때도 쓴다(export) */
export const SAFE_SEGMENT = /^[A-Za-z0-9_-]{1,64}$/;
const SAMPLE_PARAM_VALUE = z.string().regex(SAFE_SEGMENT, '경로 조각으로 안전한 문자(영문·숫자·_·-)만 쓸 수 있습니다');

/**
 * 이번 실행에서 바뀐 Next.js 페이지를 게이트가 스스로 찾아 열어 보게 한다.
 * 선언한 pageChecks는 "사람이 아는 화면"만 보므로, 새로 만든 페이지가 500을 내도 통과했다(E2 order-summary).
 */
export const AutoPageChecksSchema = z
  .object({
    /** 바뀐 페이지를 찾을 관리형 서비스. 템플릿이 nextjs여야 한다(load에서 확인) */
    service: z.string().regex(NAME),
    mode: z.enum(['http', 'browser']).default('http'),
    expectStatus: z.number().int().min(100).max(599).default(200),
    /** 한 번에 열어 보는 페이지 수 */
    maxPages: z.number().int().min(1).max(AUTO_PAGE_MAX, `maxPages는 최대 ${AUTO_PAGE_MAX}개까지 쓸 수 있습니다`).default(AUTO_PAGE_DEFAULT),
    /** 동적 세그먼트 `[id]`에 넣을 값. 값이 없는 세그먼트가 있는 라우트는 건너뛴다 */
    sampleParams: z.record(z.string(), SAMPLE_PARAM_VALUE).optional(),
    /** browser 모드에서만. 자동으로 연 페이지를 확인할 창 크기 */
    viewport: ViewportSchema.optional(),
    /**
     * ADR-078. `id`·`orderId`처럼 id로 보이는 동적 세그먼트에 sampleParams 값이 없으면
     * sampleIdFrom이 돌려준 값이나 '1'로 채워 열어 보고, 404·500만 실패로 본다(그 밖 상태는 id가 존재하지 않을 수 있어 넘어간다).
     * 생략하면 켠 것과 같다. false로 끄면 예전처럼 값이 없는 세그먼트가 있는 라우트를 건너뛴다
     */
    dynamicRouteProbe: z.boolean().optional(),
    /** dynamicRouteProbe가 켜져 있을 때, 이 api를 불러 jsonPath로 꺼낸 첫 값을 기본값('1') 대신 쓴다(목록 api에서 실제 id를 뽑을 때) */
    sampleIdFrom: WorkflowPageExpectFromApiSchema.optional(),
    /**
     * ADR-154. page 파일이 아니라 컴포넌트·유틸·layout만 바뀐 실행에서도, 그 파일을 (몇 단계 거쳐) import하는 page를 찾아 연다.
     * 생략하면 켠 것과 같다. false로 끄면 예전처럼 바뀐 page 파일만 본다
     */
    followImports: z.boolean().optional(),
  })
  .superRefine((config, ctx) => {
    if (config.viewport && config.mode !== 'browser') {
      ctx.addIssue({ code: 'custom', path: ['viewport'], message: 'viewport는 mode: browser에서만 쓸 수 있습니다' });
    }
    // record의 키는 zod가 잡지 않아(값만 검사한다) 여기서 세그먼트 이름 규칙을 본다. 경로에 들어갈 수 없는 이름은 미리 막는다
    for (const name of Object.keys(config.sampleParams ?? {})) {
      if (!SAFE_SEGMENT.test(name)) ctx.addIssue({ code: 'custom', path: ['sampleParams', name], message: '세그먼트 이름은 영문·숫자·_·-만 쓸 수 있습니다' });
    }
    if (config.sampleIdFrom && config.dynamicRouteProbe === false) {
      ctx.addIssue({ code: 'custom', path: ['sampleIdFrom'], message: 'sampleIdFrom은 dynamicRouteProbe를 끄면 쓰이지 않습니다' });
    }
  });

/** 모델 프롬프트가 아니라 실행기에서 적용하는 프로젝트별 워크플로 정책 */
export const WorkflowSchema = z
  .object({
    /** 생략하면 현재 b-studio 기본 검증 흐름을 사용한다 */
    required: z.array(WorkflowStageSchema).min(1).optional(),
    /** required에 test를 넣으면 최소 하나가 필요하다 */
    tests: z.array(WorkflowTestSchema).optional(),
    /** required에 browser_check를 넣으면 최소 하나가 필요하다 */
    pageChecks: z.array(WorkflowPageCheckSchema).optional(),
    /** required에 concurrency_check를 넣으면 최소 하나가 필요하다. 선언적 동시 요청과 결과 불변식으로 정합성을 본다 */
    concurrencyChecks: z.array(WorkflowConcurrencyCheckSchema).max(MAX_CONCURRENCY_CHECKS, `concurrencyChecks는 최대 ${MAX_CONCURRENCY_CHECKS}개까지 쓸 수 있습니다`).optional(),
    /** required에 load_check를 넣으면 최소 하나가 필요하다. 샌드박스 안에서 동시 요청의 응답 시간을 잰다 */
    loadChecks: z.array(WorkflowLoadCheckSchema).max(MAX_LOAD_CHECKS, `loadChecks는 최대 ${MAX_LOAD_CHECKS}개까지 쓸 수 있습니다`).optional(),
    /** 이번 실행에서 바뀐 Next.js 페이지를 게이트가 스스로 찾아 열어 본다(선택). example 프로젝트에는 켜지 않는다 */
    autoPageChecks: AutoPageChecksSchema.optional(),
    /** review 단계에서 한 번의 요청이 바꿀 수 있는 파일 수 상한. 넘으면 나눠서 요청하게 한다 */
    maxChangedFiles: z.number().int().min(1).optional(),
    /**
     * 한 요청 안에서 모델이 쓸 수 있는 턴(모델 호출) 상한(ADR-131). 생략하면 각 실행기의 기본값(60)을 그대로 쓴다.
     * 복잡한 요청이 많은 프로젝트는 올리고, 빠른 피드백을 바라면 낮출 수 있다. 요청 옵션(maxTurns)이 있으면 이 값보다 우선한다
     */
    maxTurns: z.number().int().min(1).max(300).optional(),
    /** 이 목록 밖의 도구는 모델이 요청해도 실행하지 않는다 */
    allowedTools: z.array(z.string().min(1)).min(1).optional(),
    /** 명령의 첫 토큰부터 비교하는 추가 차단 목록 */
    deniedCommands: z.array(z.string().min(1)).optional(),
    /** 파일 변경·서비스 실행 전에 사람 승인을 요구할 도구 */
    requireApprovalFor: z.array(z.string().min(1)).optional(),
    /** 에이전트가 변경할 수 없는 프로젝트 상대 경로 접두사 */
    protectedPaths: z.array(RELATIVE_PATH).optional(),
    /**
     * 사람이 고치는 평가 자산(테스트·채점 스크립트·기대값 파일)의 프로젝트 상대 경로. 파일 하나 또는 폴더 접두사이며 protectedPaths와 같은 형식·검사다.
     * 파일 도구는 protectedPaths와 같게 막고, 게이트는 이 경로들의 지문을 실행 시작과 견주어 바뀌면 test 단계를 실패시킨다(ADR-175)
     */
    evaluationAssets: z.array(RELATIVE_PATH).optional(),
    releaseRequires: RemovedReleaseRequiresSchema.optional(),
  })
  // 실행할 수단이 없는 단계를 필수로 두면 "선언은 됐지만 한 번도 돌지 않은" 단계가 통과처럼 보인다. 불러올 때 막는다
  .superRefine((workflow, ctx) => {
    const required = new Set(workflow.required ?? []);
    if (required.has('test') && !workflow.tests?.length) {
      ctx.addIssue({ code: 'custom', path: ['tests'], message: 'required에 test가 있으면 실행할 tests가 최소 1개 필요합니다' });
    }
    if (required.has('browser_check') && !workflow.pageChecks?.length) {
      ctx.addIssue({ code: 'custom', path: ['pageChecks'], message: 'required에 browser_check가 있으면 확인할 pageChecks가 최소 1개 필요합니다' });
    }
    if (required.has('concurrency_check') && !workflow.concurrencyChecks?.length) {
      ctx.addIssue({ code: 'custom', path: ['concurrencyChecks'], message: 'required에 concurrency_check가 있으면 실행할 concurrencyChecks가 최소 1개 필요합니다' });
    }
    if (required.has('load_check') && !workflow.loadChecks?.length) {
      ctx.addIssue({ code: 'custom', path: ['loadChecks'], message: 'required에 load_check가 있으면 실행할 loadChecks가 최소 1개 필요합니다' });
    }
    const names = new Set<string>();
    workflow.tests?.forEach((test, index) => {
      if (names.has(test.name)) ctx.addIssue({ code: 'custom', path: ['tests', index, 'name'], message: `테스트 이름 '${test.name}'이 중복됩니다` });
      names.add(test.name);
    });
    workflow.concurrencyChecks?.forEach((check, index) => {
      if (names.has(check.name)) ctx.addIssue({ code: 'custom', path: ['concurrencyChecks', index, 'name'], message: `동시 요청 확인 이름 '${check.name}'이 중복됩니다` });
      names.add(check.name);
    });
    workflow.loadChecks?.forEach((check, index) => {
      if (names.has(check.name)) ctx.addIssue({ code: 'custom', path: ['loadChecks', index, 'name'], message: `부하 확인 이름 '${check.name}'이 중복됩니다` });
      names.add(check.name);
    });
  });

/**
 * PR 자동 리뷰 라운드(ADR-074) 설정. PR을 만든 뒤 읽기 전용 리뷰어가 diff를 보고 지적하면,
 * 지적이 심각(blocker·major)할 때만 같은 세션에 고침을 요청하고 다시 리뷰한다. 결과는 항상 사람이 검토한다(자동 병합 없음).
 * 절 자체를 생략해도(아래 StudioSpecSchema의 `.default({})`) 필드별 기본값(켬·2라운드)이 채워진다
 */
export const ReviewSchema = z.object({
  /** PR을 만들거나 갱신한 뒤 자동으로 리뷰 라운드를 도는지. auto는 화면 체크박스의 기본값으로도 쓴다 */
  auto: z.boolean().default(true),
  /** 고치고 다시 리뷰하는 라운드 상한(1~3). 넘으면 사람에게 넘긴다 */
  maxRounds: z.number().int().min(1).max(3).default(2),
});

/**
 * 프로젝트 지침 파일(ADR-077). 매 실행 시작마다 세션 작업 복사본(프로젝트 루트)에서 이 파일을 읽어
 * 모델에게 넘긴다 — "반복 행동을 스크립트로 굳히기"가 만든 스크립트·요약을 다음 실행이 실제로 찾아 쓰게 하는 통로다.
 * 절 자체를 생략해도(아래 StudioSpecSchema의 `.default({})`) 필드별 기본값(켬·AGENTS.md·8,000자)이 채워진다
 */
export const GuideSchema = z.object({
  /** 읽을 파일 이름(프로젝트 루트 기준). 없으면 CLAUDE.md를 대신 찾는다(이 필드를 기본값 그대로 뒀을 때만) */
  file: z.string().default('AGENTS.md'),
  /** 프롬프트에 넣을 최대 글자 수. 넘으면 앞부분만 자르고 잘렸다는 안내를 덧붙인다 */
  maxChars: z.number().int().positive().default(8_000),
  /** 꺼두면 파일이 있어도 읽지 않는다(고정 문맥을 조금도 늘리지 않는다) */
  enabled: z.boolean().default(true),
});

/**
 * 체크포인트 커밋 제목 규칙(ADR-080). 켜면 요청 글과 바뀐 파일에서 conventional commit 형식(타입 접두어 + 한국어 요약)의
 * 제목을 만든다. 끄면 기존 "요청: ..." 형식을 그대로 쓴다. 절을 생략해도(아래 StudioSpecSchema의 `.default({})`) 켬이 기본값이다
 */
export const CheckpointsSchema = z.object({
  /** 체크포인트 커밋 제목에 conventional commit 규칙을 적용하는지 */
  conventionalCommits: z.boolean().default(true),
});

/**
 * 모델 설정. `plan`·`execute`는 계획-실행 분리(ADR-075)의 모델이었다. 그 경로는 채팅 경로와 함께 지워 지금은 읽는 코드가 없고,
 * 옛 studio.yaml이 검증을 통과하도록 필드만 남겼다. 지금 쓰는 것은 `review`(AI 리뷰)뿐이다.
 */
export const ModelsSchema = z.object({
  /** 계획을 쓰는 모델(보통 크고 비싼 모델) */
  plan: z.string().min(1).max(120).optional(),
  /** 실행을 맡는 모델(보통 작고 싼 모델) */
  execute: z.string().min(1).max(120).optional(),
  /** AI 리뷰를 맡는 모델(#1452). 리뷰마다 고른 리뷰어가 먼저다 */
  review: z.string().min(1).max(120).optional(),
});

export const StudioSpecSchema = z.object({
  version: z.literal(1),
  name: z.string().regex(NAME),
  /** 실행은 표준 compose 파일에 맡기고, studio.yaml은 스튜디오 전용 정보만 담는다 */
  compose: z.string().default('compose.yaml'),
  services: z
    .record(z.string().regex(NAME), ServiceSchema)
    .refine((services) => Object.keys(services).length > 0, '서비스가 최소 1개 필요합니다'),
  /** compose 서비스 이름 → 데이터베이스 */
  databases: z.record(z.string().regex(NAME), DatabaseSchema).optional(),
  /** compose 서비스 이름 → 컨테이너 한도. 한 샌드박스가 Docker VM 자원을 다 써서 다른 세션까지 멈추지 않게 한다 */
  resources: z.record(z.string().regex(NAME), ResourceLimitSchema).optional(),
  network: z
    .object({
      /** 기본 패키지 저장소 외에 샌드박스에서 HTTP(S)로 접속을 허용할 호스트나 평문 HTTP 경로·메서드 규칙. `*.example.com`은 하위 도메인 */
      egress: z.array(EgressRuleSchema).default([]),
    })
    .optional(),
  /** 환경 변수 이름 → 받을 서비스 */
  secrets: z.record(z.string().regex(ENV_NAME, '대문자, 숫자, 밑줄로 된 환경 변수 이름이어야 합니다'), SecretSchema).optional(),
  deploy: RemovedDeploySchema.optional(),
  /** Pi·Claude·API 에이전트에 공통으로 적용하는 실행 정책 */
  workflow: WorkflowSchema.optional(),
  repository: z
    .object({
      /**
       * 이 폴더가 모노레포의 하위 폴더일 때 켠다. 상위 Git 저장소 전체를 복제해 세션 브랜치로 작업하고 PR을 만든다.
       * 끄면(기본) 저장소 루트가 아닌 폴더는 복사본으로 시작하고 원격 연동이 없다
       */
      monorepo: z.boolean().default(false),
      /**
       * main 따라잡기(ADR-076). 기준 브랜치(main 등)가 앞서 있고 깨끗하게 병합할 수 있으면
       * AI 리뷰 라운드를 돌리거나 올리기 전에 조용히 먼저 따라잡는다. 충돌하면 건드리지 않고 넘어간다(사람이 화면에서 처리)
       */
      autoCatchUp: z.boolean().default(true),
    })
    .optional(),
  /** PR 자동 리뷰 라운드(ADR-074). 절이 없어도 기본값(켬·2라운드)이 채워진다 */
  review: ReviewSchema.default({ auto: true, maxRounds: 2 }),
  /** 프로젝트 지침 파일(ADR-077). 절이 없어도 기본값(켬·AGENTS.md·8,000자)이 채워진다 */
  guide: GuideSchema.default({ file: 'AGENTS.md', maxChars: 8_000, enabled: true }),
  /** 계획-실행 분리(ADR-075). 절이 없으면 환경 변수만 본다(둘 다 없으면 계획 호출 없음) */
  models: ModelsSchema.optional(),
  /** 체크포인트 커밋 제목 규칙(ADR-080). 절이 없어도 기본값(conventional commits 켬)이 채워진다 */
  checkpoints: CheckpointsSchema.default({ conventionalCommits: true }),
});

type HttpProbe = z.infer<typeof HttpProbeSchema>;
type SnapshotSpec = z.infer<typeof SnapshotSchema>;
export type DatabaseSpec = z.infer<typeof DatabaseSchema>;
export type ResourceLimit = z.infer<typeof ResourceLimitSchema>;
export type SecretSpec = z.infer<typeof SecretSchema>;
type ReviewSpec = z.infer<typeof ReviewSchema>;
export type GuideSpec = z.infer<typeof GuideSchema>;
type ModelsSpec = z.infer<typeof ModelsSchema>;
type CheckpointsSpec = z.infer<typeof CheckpointsSchema>;
export type WorkflowStage = z.infer<typeof WorkflowStageSchema>;
export type WorkflowSpec = z.infer<typeof WorkflowSchema>;
export type WorkflowTest = z.infer<typeof WorkflowTestSchema>;
export type WorkflowConcurrencyCheck = z.infer<typeof WorkflowConcurrencyCheckSchema>;
export type ConcurrencyExpect = z.infer<typeof ConcurrencyExpectSchema>;
export type WorkflowLoadCheck = z.infer<typeof WorkflowLoadCheckSchema>;
export type LoadExpect = z.infer<typeof LoadExpectSchema>;
export type WorkflowPageStep = z.infer<typeof WorkflowPageStepSchema>;
type WorkflowPageExpectFromApi = z.infer<typeof WorkflowPageExpectFromApiSchema>;
export type WorkflowPageCheck = z.infer<typeof WorkflowPageCheckSchema>;
export type AutoPageChecks = z.infer<typeof AutoPageChecksSchema>;
type PolicyRule = z.infer<typeof PolicyRuleSchema>;
export type ExternalPolicy = z.infer<typeof ExternalPolicySchema>;
export type EgressRule = z.infer<typeof EgressRuleSchema>;
type PreviewKind = z.infer<typeof PreviewKindSchema>;
export type ManagedServiceSpec = z.infer<typeof ManagedServiceSchema>;
export type ExternalServiceSpec = z.infer<typeof ExternalServiceSchema>;
type ServiceSpec = z.infer<typeof ServiceSchema>;
export type StudioSpec = z.infer<typeof StudioSpecSchema>;


/**
 * 검증은 Rust(`crates/jangseung-guard/src/spec_schema/`)가 한다(3단계 (b)). Zod 정의는 타입(`z.infer`)과
 * 스키마 객체의 나머지 표면(`shape` 등)을 그대로 지키기 위해 남기고, `parse`·`safeParse`만 Rust로 바꾼다.
 * 옛 Zod 동작은 지웠다(#1347).
 */
type RustIssue = { path: Array<string | number>; message: string };

function useRust<T extends z.ZodType>(schema: T, name: string): T {
  const safeParse = (value: unknown): { success: true; data: unknown } | { success: false; error: z.ZodError } => {
    const encoded = value === undefined ? undefined : encodeSchema(value);
    const result = decodeSchema<{ ok: boolean; value?: unknown; issues?: RustIssue[] }>(native.specValidateOptional(name, encoded));
    if (result.ok) return { success: true, data: result.value };
    return {
      success: false,
      error: new z.ZodError((result.issues ?? []).map((issue) => ({ code: 'custom', path: issue.path, message: issue.message }) as never)),
    };
  };
  (schema as unknown as { safeParse: unknown }).safeParse = safeParse;
  (schema as unknown as { parse: unknown }).parse = (value: unknown) => {
    const result = safeParse(value);
    if (result.success) return result.data;
    throw result.error;
  };
  return schema;
}

for (const [schema, name] of [
  [HttpProbeSchema, 'HttpProbeSchema'],
  [PreviewKindSchema, 'PreviewKindSchema'],
  [HttpMethodSchema, 'HttpMethodSchema'],
  [SnapshotSchema, 'SnapshotSchema'],
  [ManagedServiceSchema, 'ManagedServiceSchema'],
  [PolicyRuleSchema, 'PolicyRuleSchema'],
  [EgressRuleSchema, 'EgressRuleSchema'],
  [ExternalPolicySchema, 'ExternalPolicySchema'],
  [ExternalServiceSchema, 'ExternalServiceSchema'],
  [ServiceSchema, 'ServiceSchema'],
  [ResourceLimitSchema, 'ResourceLimitSchema'],
  [DatabaseSchema, 'DatabaseSchema'],
  [SecretSchema, 'SecretSchema'],
  [WorkflowStageSchema, 'WorkflowStageSchema'],
  [WorkflowTestSchema, 'WorkflowTestSchema'],
  [ConcurrencyExpectSchema, 'ConcurrencyExpectSchema'],
  [WorkflowConcurrencyCheckSchema, 'WorkflowConcurrencyCheckSchema'],
  [LoadExpectSchema, 'LoadExpectSchema'],
  [WorkflowLoadCheckSchema, 'WorkflowLoadCheckSchema'],
  [WorkflowPageStepSchema, 'WorkflowPageStepSchema'],
  [WorkflowPageExpectFromApiSchema, 'WorkflowPageExpectFromApiSchema'],
  [WorkflowPageCheckSchema, 'WorkflowPageCheckSchema'],
  [AutoPageChecksSchema, 'AutoPageChecksSchema'],
  [WorkflowSchema, 'WorkflowSchema'],
  [ReviewSchema, 'ReviewSchema'],
  [GuideSchema, 'GuideSchema'],
  [CheckpointsSchema, 'CheckpointsSchema'],
  [ModelsSchema, 'ModelsSchema'],
  [StudioSpecSchema, 'StudioSpecSchema'],
] as const) {
  useRust(schema, name);
}
