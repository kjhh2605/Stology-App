# 랜딩사이트 이미지 자료

기능 소개 장면은 이미지·영상 파일을 쓰지 않는다. 모든 장면은 실제 앱 UI를 재현한 DOM/CSS(지식지도는 Canvas 2D)로 브라우저에서 바로 그린다(`landing/src/scenes/`). 이 폴더에는 AI 연결 섹션의 공급자 아이콘만 남는다.

| 경로 | 용도 | 출처 |
|---|---|---|
| `providers/` | AI 연결 섹션의 공급자 식별 아이콘(Claude · Codex · Antigravity) | [아이콘 기록](providers/README.md) |

브랜드 마크 `public/mark.png`는 앱 아이콘에서 [추출 스크립트](../../scripts/extract-icon-s.py)로 만들었고, 공유 이미지 `public/og-ko.jpg`·`og-en.jpg`는 [카드 렌더러](../../scripts/og/card.html)로 만든다.

## 지운 자산 (이력)

- 2026-12 개편: 앱 기준 캡처(`app-overview.jpg`·`pdf-overview.jpg`), 노트 장면 배경(`map-graph-crop.jpg`), 별 캐릭터 스프라이트(`hero/`), 마무리 섹션의 35초 소개 영상과 포스터(`intro/`), 시연 PDF(`psychology-demo.pdf`)를 지웠다. 소개 영상은 옛 UI와 심리학 예시 자료를 담고 있어 새 사이트의 예시(지구과학 「계절은 왜 생길까」)와 맞지 않았다. 모두 Git 이력에서 꺼낼 수 있다.
- 2026-11-24: 06 섹션의 캡처 `map-overview.jpg`를 지식지도 장면으로 바꾸면서 지웠다(ADR-040).
- 2026-11-23: 실제 앱 녹화 `demos/<id>.mp4`·`.jpg` 29쌍, `manifest.json`, 인코더 `encode-recordings.py`를 DOM 장면으로 바꾸면서 지웠다(ADR-025). 2026-11-23 이전 커밋에 있다.
