# Stology 소개 사이트 (한국어 · 영어)

Stology를 처음 듣는 사람에게 공부를 위한 에이전트 환경(ASE)으로 소개하는 독립 정적 사이트다. 한국어 `/`와 영어 `/en/` 두 페이지를 만든다. 첫 화면에서 핵심 기능 여섯 가지(필기 · 휴대폰 촬영 · 질문 · 정리 · 구술 면접 · 지식지도)를 앱 화면 재현으로 빠르게 보여 주고, 더 알고 싶은 사람은 아래로 내려가 기능별 탭과 '모든 기능' 목록(91개)에서 자세히 찾아보게 한다. 기능 시연은 영상이 아니라 실제 앱 UI를 재현한 브라우저 장면이며, 예시 데이터는 누구나 아는 주제(지구과학 「계절은 왜 생길까」)로 채운다. 제품 범위는 [제품 정책](../app/docs/product-policy.md), 단축키는 [앱 단축키 문서](../app/docs/keyboard-shortcuts.md)를 기준으로 한다.

## 로컬 실행

Node.js 20.19 이상과 npm이 필요하다. 아래 명령은 저장소 루트 기준이다.

```sh
npm install --prefix landing
npm run dev --prefix landing          # http://127.0.0.1:5173/ 와 /en/
npm run check --prefix landing        # 기능 목록·장면·한영 문구·버전 정적 검사
npm run build --prefix landing        # landing/dist/ (index.html, en/index.html, 404.html)
npm run preview --prefix landing
```

배포 시 환경변수(없으면 해당 기능은 조용히 꺼진다):

| 변수 | 역할 |
|---|---|
| `VITE_SITE_URL` | 공개 주소(예: `https://stology.app`). 있으면 canonical·hreflang(ko/en/x-default)·`og:url`과 절대 경로 `og:image`를 넣는다 |
| `VITE_UMAMI_ID` | Umami 웹사이트 ID. 있으면 쿠키 없는 방문 분석 스크립트를 넣는다 |
| `VITE_UMAMI_SRC` | Umami 스크립트 주소(기본 `https://cloud.umami.is/script.js`) |

빌드 결과 `landing/dist/`를 정적 호스팅의 사이트 루트에 올린다. 자산 URL은 `/` 기준이라 하위 경로 배포에는 조정이 필요하다. `public/updates/appcast.xml`은 앱의 Sparkle 업데이트 피드이므로 지우거나 옮기지 않는다. 빌드 시 현재 버전의 DMG가 피드에 없으면 다운로드 버튼에 배포 준비 중이라고 표시한다.

### 버전은 한 곳에서

새 버전을 게시하면 `src/config.js`의 `DOWNLOAD_VERSION`만 바꾼다. 다운로드 주소, 화면의 요구 사항 줄(`{version}`), FAQ, HTML 구조화 데이터의 `softwareVersion`(`%DOWNLOAD_VERSION%`, 빌드할 때 채움)이 모두 이 값을 쓴다. 문구에 버전 번호를 직접 적으면 `npm run check`가 실패한다. 공유 미리보기 이미지에는 버전을 넣지 않는다.

## 페이지 구성

한 화면에 한 가지 메시지만 두고, 깊이는 아래로 내려갈수록 늘어난다.

1. **첫 화면**: 한 줄 제목 「필기도 질문도 이제 한 화면에서.」, 한 문장 설명, 다운로드 단추, 요구 사항. 바로 아래 앱 창 하나가 필기 → 휴대폰 촬영 → 질문 → 정리 → 구술 면접 → 지식지도를 차례로 보여 준다. 탭을 누르면 그 장면에 머물고, 멈춤 단추가 있다. 노트북 화면에서도 앱 창이 한눈에 들어오도록 너비를 화면 높이에 맞춘다.
2. **약속 세 개**: 새로 구독할 필요 없음 · 파일은 내 Mac에 · 계정 없이도 바로.
3. **핵심 기능 01–05**(필기 · 질문 · 정리 · 구술 면접 · 브라우저 번역)에서 탭을 누르면 장면과 설명이 바뀐다. 필기의 PDF·PPTX 탭에서 모두 보기를 누르면 PDF·슬라이드 목록으로 이동하고, 나머지 필기 탭은 노트 목록으로 이어진다.
4. **06 지식지도**: 앱의 3D 지식지도를 Canvas로 옮긴 조작 장면.
5. **AI 연결**: 쓰던 계정(Claude · ChatGPT)을 공식 CLI로 연결한다는 구조와 사실 세 개, 데이터 안내.
6. **모든 기능**: 91개 기능을 10개 분류로 보여 준다. 처음에는 핵심 9개만 보이고 '모두 보기'로 펼친다. 이름·단축키·분류·설명으로 검색하며 더 잘 맞는 기능이 앞에 온다(수식키 순서와 `cmd`·`shift` 같은 낱말도 알아듣는다). ▶가 있는 기능은 미리보기 창에서 장면을 보고 이전·다음으로 넘긴다.
7. **시작하기**(세 단계) → **FAQ**(한글 11개 · 영어 12개) → **마무리**(다운로드 · Discord) → **푸터**(릴리스 노트 · Discord · 데이터 안내).

가격·요금제는 적지 않는다(사용자 결정). 앱 UI가 한국어뿐이므로 장면 속 UI 글자(버튼·탭·상태 문구)는 두 언어 모두 한국어이고, 사용자 데이터(과목·파일 이름·본문·질문·답)만 페이지 언어를 따른다. 영어 페이지는 요구 사항과 FAQ에 인터페이스가 한국어임을 밝힌다.

## 구조

| 경로 | 역할 |
|---|---|
| [index.html](index.html) · [en/index.html](en/index.html) | 언어별 문서·검색·공유 메타 정보, `SoftwareApplication` 구조화 데이터 |
| [404.html](404.html) | 없는 주소 안내(한·영). 스크립트 없이 혼자 뜬다 |
| [vite.config.js](vite.config.js) | 세 페이지 입력, `%DOWNLOAD_VERSION%` 채우기, 두 언어 페이지에 공유 이미지·canonical·hreflang 태그 삽입(404 제외) |
| [src/main.js](src/main.js) | 페이지 조립, 첫 화면 투어·기능 탭·지식지도 재생, 모든 기능 검색·분류·미리보기, 대화상자, 언어 전환, 분석 이벤트 |
| [src/i18n/ko.js](src/i18n/ko.js) · [src/i18n/en.js](src/i18n/en.js) | 모든 문구. 섹션 카피, 기능 91개의 이름·설명·위치, 장면 안의 사용자 데이터(`scenes`), 지식지도 영어 번역표(`scenes.atlas`), 공유 카드 문구(`og`) |
| [src/feature-search.js](src/feature-search.js) | 언어별 동의어와 단축키 검색. QR·휴대폰을 찾으면 사진 카드에서 촬영 장면을 먼저 연다 |
| [src/scenes/photo-scenes.js](src/scenes/photo-scenes.js) · [src/photo-scenes.css](src/photo-scenes.css) | 사진 배치와 휴대폰 촬영 시연. 필요할 때 불러오며 QR 무늬는 연결되지 않는 예시다 |
| [src/catalog.js](src/catalog.js) | 기능 목록(언어 중립): id·분류·단축키·장면·핵심 여부. 순서가 곧 보이는 순서 |
| [src/config.js](src/config.js) · [src/analytics.js](src/analytics.js) | 배포 상수(버전·다운로드·Discord)와 분석 래퍼 |
| [src/scenes/runtime.js](src/scenes/runtime.js) | 타임라인·재생기(화면 밖·백그라운드 정지, 동작 줄이기), 타이핑·선택·키캡 토스트·포인터, 프레임 축소와 좁은 화면 카메라 |
| [src/scenes/frames.js](src/scenes/frames.js) · [kit.js](src/scenes/kit.js) | 앱 화면 재현(사이드바·문서 카드·PDF 카드·자료/AI 패널·면접 카드·메뉴·대화상자)과 장면 공용 도구 |
| [src/scenes/ui-labels.js](src/scenes/ui-labels.js) | 앱 화면에 적힌 글자(UI 크롬)와 그 출처 파일 |
| [src/scenes/note-scenes.js](src/scenes/note-scenes.js) · [pdf-scenes.js](src/scenes/pdf-scenes.js) · [ai-scenes.js](src/scenes/ai-scenes.js) · [interview-scenes.js](src/scenes/interview-scenes.js) | 노트·PDF 필기·학습도우미와 정리·구술 면접 장면 |
| [src/scenes/atlas-loop.js](src/scenes/atlas-loop.js) · [atlas-engine.js](src/scenes/atlas-engine.js) · [atlas-data.js](src/scenes/atlas-data.js) | 지식지도 장면(필요할 때 따로 받는 청크). 엔진은 앱 `app/ui/src/graph.rs`·`graph_math.rs`의 배치·카메라·강조·이름표를 옮긴 Canvas 2D 렌더러, 데이터는 예시 과목 지구과학의 개념 31개 |
| [src/scenes/index.js](src/scenes/index.js) | 장면 목록. 첫 화면 투어·기능 탭·미리보기가 같은 장면을 쓴다 |
| [src/app-tokens.css](src/app-tokens.css) · [src/app-ui.css](src/app-ui.css) | 앱 밝은 테마 값(`app/ui/src/theme.rs`)과 재현 UI 스타일 |
| [src/style.css](src/style.css) · [src/sections.css](src/sections.css) | 페이지 스타일(밝은 바탕 · 인디고 · 노란 형광펜)과 섹션별 배치 |
| [public/](public/) | 브랜드 마크 `mark.png`(앱 아이콘에서 [추출](scripts/extract-icon-s.py)), 공유 이미지 `og-ko.jpg`·`og-en.jpg`, [SUIT 가변 글꼴](public/fonts/)과 OFL, [공급자 아이콘](public/media/providers/README.md), Sparkle `updates/appcast.xml` |
| [scripts/check-catalog.mjs](scripts/check-catalog.mjs) | 정적 검사 |
| [scripts/og/](scripts/og/) | 공유 이미지 렌더러(`card.html`)와 캡처·저장 스크립트 |
| [qa/](qa/) | 브라우저 검증 스크립트 |

런타임 프레임워크와 외부 라이브러리 없이 Vite로 묶은 HTML·CSS·JavaScript다. 각 페이지는 해당 언어의 문구 모듈만 미리 받는다. 지식지도는 Canvas 2D로 그리고 나머지 장면에는 DOM·CSS·SVG를 쓴다. 영상·WebGL은 쓰지 않는다.

### 장면

장면은 앱의 토큰(색·모서리·글꼴)으로 그린 프레임 위에서 입력 → 선택 → 키 → 결과 순서로 재생된다. 프레임은 설계 픽셀(첫 화면 앱 창 1120×700, 기능 탭·미리보기 880×560)로 그린 뒤 `transform: scale`로 컨테이너 폭에 맞추므로 글이 다시 흐르지 않는다. 폭이 620px보다 좁으면 장면이 지금 움직이는 부분(문단·답변·면접 카드 등)을 확대해 따라간다. 키를 누르는 순간 프레임 아래에 키캡이 뜨고, 글리프 순서는 앱 문서 표기를 따른다.

화면 밖이나 백그라운드 탭에서는 멈추고, 시스템 '동작 줄이기'에서는 마지막 상태를 바로 보여 준다. 장면 하나가 끝나면 다음 탭으로 넘어가고, 사용자가 탭을 고르면 그 장면을 반복한다.

### 지식지도 장면

06 섹션은 앱의 지식지도 화면(지도 카드 + 오른쪽 '지도 탐색' 패널의 개념과 원본 근거)을 재현해 조작 순서만 보여 준다. 돌려 보기 → 개념 열기 → 배운 곳(강의 PDF 쪽수) → 전체 보기 → 다시 돌려 개념 검색·Enter → 내 질문에서 배운 곳 → 연결 문장으로 이동. 첫 화면 투어는 같은 장면의 짧은 판(지도 펼치기 → 돌려 보기 → 개념 열기 → 배운 곳)을 쓴다.

- 지도는 앱과 같은 결정적 배치(FNV 해시 시드)·원근 카메라·감쇠 회전·선택 시 자기중심 배치·강조·이름표 우선순위를 따른다. Metal 구체는 같은 조명식으로 칠한 스프라이트, 깊이는 먼 것부터 칠하는 근사다.
- 앱은 선택한 개념 주변을 지금 카메라 쪽으로 펼치므로 각도에 따라 가까운 구체가 이웃을 가린다. 장면이 개념을 열기 전에 끄는 거리(`ATLAS_DRAGS`)는 [구도 검사](qa/atlas-composition.mjs)로 골랐다. 데이터·순서·장면 크기(`ATLAS_VIEW`)를 바꾸면 `node landing/qa/atlas-composition.mjs --scan`으로 다시 고른다.
- 영어 페이지는 개념·단원·자료 이름과 장면에 보이는 설명·인용을 `en.js`의 번역표로 바꾼다. 관계 이름과 앱 UI 문구는 한국어 그대로다.

### 공유 미리보기 이미지

`public/og-ko.jpg`·`og-en.jpg`(1200×630)는 [scripts/og/card.html](scripts/og/card.html)이 그린다. 제목은 `hero.title`, 설명은 `og.lead`, 오른쪽 앱 화면은 첫 화면 투어의 '질문' 장면 끝 상태다. 문구나 장면을 바꾸면 개발 서버를 띄운 채 다시 만든다.

```sh
aside repl --file landing/scripts/og/capture.js > /tmp/og.txt && node landing/scripts/og/save.mjs /tmp/og.txt
```

### 측정

`src/analytics.js`의 `track(name, props)`는 Umami가 없으면 아무 일도 하지 않는다. 이벤트: `download_click{place, lang}`(header·hero·start·closing), `outbound{place, lang}`(Discord·릴리스 노트), `feature_preview{id, lang}`, `faq_open{id}`, `data_notice_open`, `lang_switch{to}`. 푸터의 데이터 안내가 사이트와 앱의 전송 범위를 설명한다.

### 한국어·영어

언어별로 URL을 나눈다(`/`, `/en/`). 머리글의 `KO · EN`은 다른 언어 페이지로 가는 링크이며 현재 해시를 유지한다. 자동 리디렉션은 하지 않는다. `VITE_SITE_URL`이 있을 때 두 페이지가 서로를 hreflang으로 가리키고 `x-default`는 한국어다.

## 검사와 검증

`npm run check --prefix landing`은 기능 수(91)·핵심 수(9)·id 중복·분류 순서, 장면 함수 존재, 단축키가 앱 문서에 있는지, 한·영 문구 키와 배열 길이, 가격·무료 표현과 지원하지 않는 도구 이름, 지식지도 영어 번역표와 검색어의 첫 결과, 버전 단일 출처, 필요한 정적 파일을 검사한다. 정적 검사는 장면이 '있는지'만 보며 화면 검증을 대신하지 않는다.

브라우저 검증은 Aside REPL 스크립트로 한다. 개발 서버를 띄운 뒤 실행하고, 각 스크립트 머리 주석에 무엇을 증명하고 무엇을 증명하지 않는지 적었다. 설정은 파일 앞에 `globalThis.QA = {...}`를 붙여 바꾼다(기본 주소 `http://127.0.0.1:5173/`).

| 스크립트 | 확인하는 것 |
|---|---|
| [qa/page.js](qa/page.js) | 한 언어·한 화면 크기에서 첫 화면, 투어 탭, 기능 탭, 지식지도 캔버스, 검색 순위·분류·빈 안내·접기, 미리보기(열기·순서·창 안 맞춤·포커스 복귀), 언어 링크, FAQ, 데이터 안내, 오류. `shots: true`면 구간별 화면을 내보낸다 |
| [qa/scenes.js](qa/scenes.js) | 모든 장면을 빠르게 감아 한 바퀴씩 돌려 오류와 길이를 본다. 동작 줄이기 상태도 그린다 |
| [qa/save-shots.mjs](qa/save-shots.mjs) | 위 스크립트 출력에서 화면 캡처를 꺼낸다(저장소에 넣지 않는다) |
| [qa/atlas-composition.mjs](qa/atlas-composition.mjs) | 지식지도 장면이 여는 개념이 이웃에 가려지지 않는 회전 거리를 Node에서 계산한다 |

```sh
aside repl --file landing/qa/page.js
(echo "globalThis.QA={lang:'en',width:390,height:844,reduced:true,shots:true};"; cat landing/qa/page.js) > /tmp/qa.js
aside repl --file /tmp/qa.js > /tmp/qa.txt && node landing/qa/save-shots.mjs /tmp/qa.txt
```

이 검증은 실제 Mac 앱의 동작이나 배포 환경을 증명하지 않는다. 장면이 앱 화면과 같은지는 캡처를 눈으로 보고 판단한다.

## 이력

2026-12 개편에서 사이트를 처음부터 다시 구성했다. 어두운 테마, 은하수·별 캐릭터 히어로, 마무리 섹션의 35초 소개 영상(옛 UI와 심리학 예시 자료), 노트 16·PDF 13 항목 중심의 기능 탐색기와 옛 브라우저 검증 스크립트를 걷어 내고, 밝은 테마와 첫 화면 투어·핵심 기능 탭·모든 기능 목록 구조로 바꿨다. 지운 파일(소개 영상과 포스터, 별 스프라이트와 렌더 스크립트, 기준 캡처, 옛 공유 이미지 렌더러)은 Git 이력에서 꺼낼 수 있다. 이전 녹화 자산의 처리는 [미디어 기록](public/media/README.md)을 본다.

랜딩 코드만 수정할 때는 Mac 앱 테스트·재설치가 필요하지 않다. 앱 코드를 함께 수정했다면 저장소 [작업 규칙](../AGENTS.md)을 따른다.
