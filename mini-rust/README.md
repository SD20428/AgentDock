# AgentDock Mini (Rust 버전)

`mini/`(Python + C)를 **Rust 하나로 다시 만든 버전**입니다. 기능·명령·출력 문구·DB 형식은 Python 버전과 같습니다.

여러 AI 코딩 에이전트(또는 일반 명령)를 한 프로젝트에서 **동시에** 실행해도 서로의 파일을 덮어쓰지 않게 하는 작은 관리 도구입니다.
전체 작업을 입력하면 관리 AI가 하위 작업으로 나누고, 작업마다 Git 브랜치와 worktree를 따로 만들어 병렬로 실행하고(실행기 `agentrun`),
관리 AI가 검토한 뒤 순서대로 병합하며 충돌은 충돌 부분만 골라 해결합니다. 해결할 수 없으면 원본을 그대로 두고 사용자에게 알립니다.

설계와 알고리즘 설명은 Python 버전 문서([../mini/docs/DESIGN.md](../mini/docs/DESIGN.md), [../mini/docs/DEMO.md](../mini/docs/DEMO.md))가 그대로 맞습니다.
아래에는 Rust 버전에서 달라진 점과 사용법만 적습니다.

## 실행 환경

| 항목 | 기준 |
| --- | --- |
| OS | Linux / WSL2. **Windows 네이티브는 지원하지 않습니다**(프로세스 그룹, 시그널 등 POSIX 기능을 씁니다) |
| Rust | 1.95 이상(egui 0.37 기준, CLI만이면 1.89). `rustup`으로 설치 |
| C 컴파일러 | `cc`(gcc). SQLite 를 함께 빌드(rusqlite `bundled`)하는 데만 씁니다 |
| Git | 2.30 이상 |
| 화면 | egui(OpenGL). WSL에서는 WSLg(Windows 11) 필요. 한글은 시스템 글꼴(나눔고딕, Noto CJK, 맑은 고딕 등)을 찾아 씁니다 |
| AI CLI | `claude` 또는 `codex`(로그인 필요). 없으면 `--manager mock --agent mock`으로 시연만 할 수 있습니다 |

Python·tkinter·gcc/make 는 더 이상 필요 없습니다.

## 빌드와 설치

```bash
cd mini-rust
cargo build --release          # target/release/ 에 agentdock, agentrun, overlap
cargo test                     # Rust 테스트(단위 + 통합)
sh setup.sh                    # 확인 → 빌드 → agentdock 명령과 'AgentDock Mini' 앱 바로가기 등록
```

- `make`, `make test`, `make clean`도 쓸 수 있습니다. `make test`는 `cargo test`에 더해 **C 버전의 통합 테스트(`mini/c/tests`)를 Rust 실행기에 그대로 돌려** 동작이 같은지 확인합니다.
- 화면 없이 CLI만: `cargo build --release --no-default-features` (egui 를 빌드하지 않아 빠름).
- 세 실행 파일은 같은 폴더에 있어야 합니다. 다른 곳에 두려면 `AGENTDOCK_MINI_BIN`으로 폴더를 알려 줍니다.
- `setup.sh`는 Python 버전과 같은 이름(`~/.local/bin/agentdock`, `agentdock-mini.desktop`)으로 등록하므로, 둘 중 마지막에 설치한 쪽이 쓰입니다. 지우려면 `sh setup.sh --uninstall`.

## 사용법

`agentdock`(또는 `cargo run --release --`) 뒤에 Python 버전의 `python3 -m agentdock_mini` 와 같은 명령을 씁니다.

```bash
agentdock auto <프로젝트|경로> "<전체 작업>" [--manager mock|claude|codex] [--agent mock|claude|codex] \
                                            [--parallel 2] [--max-tasks 5] [--timeout 600]
agentdock runs [<프로젝트>]
agentdock run-show <runID>
agentdock project add <이름> <경로> [--no-init]
agentdock project list
agentdock task add <프로젝트> "<제목>" --agent mock|shell|claude|codex --input "<프롬프트 또는 명령>" [--timeout 600]
agentdock task list [<프로젝트>]
agentdock run [<프로젝트>] [--parallel 2]
agentdock logs <작업ID> [--follow]
agentdock diff <작업ID>
agentdock check <프로젝트>
agentdock merge <작업ID>
agentdock cancel <작업ID>
agentdock gui                   # 인자 없이 실행해도 화면이 열립니다
```

종료 코드(`auto`): `0` 모두 병합됨, `2` 사용자 확인이 필요한 작업이 있음, `1` 오류, `130` Ctrl+C로 중단.

### 5분 시연

```bash
cd mini-rust && cargo build --release
export AGENTDOCK_MINI_HOME=/tmp/agentdock-demo-home
rm -rf /tmp/demo-shop /tmp/demo-shop.worktrees "$AGENTDOCK_MINI_HOME"
mkdir -p /tmp/demo-shop && printf "print('쇼핑몰')\n" > /tmp/demo-shop/app.py

# 저장소 자동 준비 → 분할 → 병렬 실행 → 검토 → 순서대로 병합(app.py 충돌 자동 해결) → 정리
./target/release/agentdock auto /tmp/demo-shop "app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성" --parallel 3 --manager mock --agent mock
./target/release/agentdock run-show 1

# 해결할 수 없는 충돌 → 사용자 알림, 원본은 병합 전 상태 그대로 (종료 코드 2)
./target/release/agentdock auto demo-shop "app.py 에 회원가입 추가, app.py 에 쿠폰 추가 해결불가" --manager mock --agent mock
```

## Python + C 버전과의 대응

| Python / C (`mini/`) | Rust (`mini-rust/`) | 비고 |
| --- | --- | --- |
| `agentdock_mini/db.py` | `src/db.rs` | rusqlite. **스키마가 같아 같은 DB 파일(`~/.agentdock-mini/data.db`)을 함께 쓸 수 있습니다** |
| `gitops.py` | `src/gitops.rs` | git 은 인자 배열로만 호출. `merge_with_resolver`의 resolver 는 `Ok(Some)/Ok(None)/Err` |
| `runner.py` | `src/runner.rs` | `shlex.split` 은 `shell_split`으로 직접 구현 |
| `scheduler.py` | `src/scheduler.rs` | 작업 하나 = 스레드 하나, `Condvar`로 깨움 |
| `manager.py` | `src/manager.rs` | 프롬프트 문구는 같은 상수. `ManagerApi` 트레이트로 테스트 때 가짜로 바꿔 끼움 |
| `mock_manager.py` | `src/mock_manager.rs` | 같은 프롬프트 → JSON 응답 경로 |
| `mock_agent.py` (`python -m ...`) | `src/mock_agent.rs` (`agentdock mock-agent ...`) | 숨은 하위 명령 |
| `pipeline.py` | `src/pipeline.rs` | 이벤트는 dict 대신 `PipelineEvent` 열거형 |
| `actions.py`, `overlap.py` | `src/actions.rs`, `src/overlap.rs` | 조사(은/는) 고르기 포함 |
| `gui_logic.py` | `src/gui_logic.rs` | 화면 없이 테스트 |
| `gui.py` (tkinter) | `src/gui.rs` (egui) | 같은 배치. 폴더 고르기는 zenity/kdialog 가 있으면 쓰고, 없으면 경로를 입력 |
| `__main__.py` (argparse) | `src/cli.rs` (clap) | 같은 명령과 옵션 |
| `c/agentrun.c` | `src/bin/agentrun.rs` | 같은 JSON Lines 형식·종료 코드·신호 처리(poll, 프로세스 그룹, SIGTERM→3초→SIGKILL) |
| `c/overlap.c`, `c/hashset.c` | `src/bin/overlap.rs`, `src/hashset.rs` | 해시 셋 직접 구현(FNV-1a, 체이닝, 3/4 재해싱, 넣은 순서 유지) |
| `c/json_out.c` | (serde_json) | JSON 이스케이프는 serde_json 이 한다 |

달라진 점
- 한 언어(Rust)라서 "두 언어 사이의 약속"은 없어졌지만, `agentrun`·`overlap`은 여전히 **따로 실행되는 프로그램**이고 같은 JSON Lines 형식으로 말합니다. 그래서 C 버전 테스트를 그대로 돌릴 수 있습니다.
- 첫 커밋의 기본 `.gitignore`에 `target/`을 더했습니다.
- mock 작업자는 `.rs` 파일에도 `//` 주석으로 줄을 덧붙입니다.
- 앱이 C 실행기를 직접 빌드하던 기능은 없습니다(세 실행 파일이 `cargo build`로 함께 만들어집니다).

## 테스트

| 테스트 | 내용 |
| --- | --- |
| `src/*` 단위 테스트 | 해시 셋(FNV-1a 공식 값, 2만 개 재해싱), DB(예전 DB 파일 이전 포함), slug, 조사, shlex, 경로 찾기, 화면 문자열 |
| `tests/git_test.rs` | 저장소 자동 준비, 비밀 파일 거부, worktree, 병합·충돌 해결, 되돌림, 정리 |
| `tests/manager_test.rs` | 충돌 블록 나누기·합치기, **블록 밖 원문 바이트 보존**, 분할·검토 규칙, JSON 추출, 가짜 claude/codex 실행 파일(명령 모양, 재요청, 시간 초과, 표준 입력) |
| `tests/flow_test.rs` | 실제 `agentrun`+mock 작업자로 병렬 실행·취소, 자동 흐름 전체(충돌 자동 해결, 해결 불가 알림, 거부·실패, 중단), CLI 실행 파일 |
| `make test` | 위 + `mini/c/tests`(agentrun/overlap 경계 사례 51개)를 Rust 실행 파일에 실행 |

테스트는 임시 폴더에 Git 저장소와 데이터 폴더를 만들어 쓰므로 실제 데이터에 영향을 주지 않습니다.

## 폴더 구조

```
mini-rust/
├── Cargo.toml, Makefile, setup.sh, agentdock(실행 스크립트)
├── src/
│   ├── main.rs           # agentdock 진입점(CLI·GUI·mock-agent)
│   ├── lib.rs            # 모듈 목록
│   ├── bin/agentrun.rs   # 실행·감시기
│   ├── bin/overlap.rs    # 겹침 검사기
│   └── *.rs              # db, gitops, runner, scheduler, manager, pipeline, gui ...
├── tests/                # 통합 테스트
└── assets/agentdock.png  # 앱 아이콘
```
