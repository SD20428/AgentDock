#!/bin/sh
# AgentDock Mini 설치 스크립트 (Linux / WSL2)
#   sh setup.sh              필요한 프로그램 확인 → C 실행기 빌드 → agentdock 명령과 앱 바로가기 등록
#   sh setup.sh --test       위 과정 + make test
#   sh setup.sh --no-link    명령·바로가기를 등록하지 않음(빌드와 확인만)
#   sh setup.sh --uninstall  등록한 명령·바로가기만 지움(데이터 폴더 ~/.agentdock-mini 는 남김)
# WSL2(Windows 11, WSLg)에서는 바로가기가 Windows 시작 메뉴에도 "AgentDock Mini"로 나타난다.
set -e
MINI_DIR=$(cd "$(dirname "$(readlink -f "$0")")" && pwd)
APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
DESKTOP_FILE="$APPS_DIR/agentdock-mini.desktop"
LINK_FILE="$HOME/.local/bin/agentdock"
RUN_TEST=0
LINK=1
for arg in "$@"; do
    case "$arg" in
        --test) RUN_TEST=1 ;;
        --no-link) LINK=0 ;;
        --uninstall)
            [ -L "$LINK_FILE" ] && rm -f "$LINK_FILE" && echo "지움: $LINK_FILE"
            [ -f "$DESKTOP_FILE" ] && rm -f "$DESKTOP_FILE" && echo "지움: $DESKTOP_FILE"
            command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APPS_DIR" 2>/dev/null || true
            echo "등록을 지웠습니다. 작업 기록(~/.agentdock-mini)과 이 폴더는 그대로입니다."
            exit 0 ;;
        *) echo "알 수 없는 옵션: $arg"; exit 2 ;;
    esac
done

fail=0
need() {  # need <명령> <설치 안내>
    if command -v "$1" >/dev/null 2>&1; then
        echo "  [확인] $1"
    else
        echo "  [없음] $1 — $2"
        fail=1
    fi
}

echo "== 1. 필요한 프로그램 =="
case "$(uname -s)" in
    Linux) ;;
    *) echo "  Linux 또는 WSL2 에서만 동작합니다(fork·시그널 같은 POSIX 기능 사용). Windows 는 WSL2 안에서 실행하세요."; exit 1 ;;
esac
need python3 "sudo apt install python3"
need gcc "sudo apt install build-essential"
need make "sudo apt install build-essential"
need git "sudo apt install git"
if command -v python3 >/dev/null 2>&1; then
    if ! python3 -c 'import sys; sys.exit(sys.version_info < (3, 10))'; then
        echo "  [없음] Python 3.10 이상이 필요합니다 (현재 $(python3 -V 2>&1))"
        fail=1
    elif python3 -c 'import tkinter' 2>/dev/null; then
        echo "  [확인] tkinter (앱 화면)"
    else
        echo "  [없음] tkinter — 앱 화면에 필요합니다: sudo apt install python3-tk"
        fail=1
    fi
fi
[ "$fail" -eq 0 ] || { echo "위 프로그램을 설치한 뒤 다시 실행하세요."; exit 1; }

echo "== 2. AI CLI =="
ai=0
if command -v claude >/dev/null 2>&1; then
    ai=1
    if claude auth status 2>/dev/null | grep -q '"loggedIn": true'; then
        echo "  [확인] claude (로그인됨)"
    else
        echo "  [주의] claude 가 로그인돼 있지 않습니다. 터미널에서 claude 를 한 번 실행해 로그인하세요."
    fi
fi
if command -v codex >/dev/null 2>&1; then
    ai=1
    echo "  [확인] codex (로그인이 안 돼 있으면 codex login)"
fi
if [ "$ai" -eq 0 ]; then
    echo "  [없음] claude 나 codex 중 하나가 필요합니다."
    echo "         먼저 npm config set prefix ~/.local  (sudo 없이 설치, EACCES 오류 방지)"
    echo "         claude: npm install -g @anthropic-ai/claude-code   codex: npm install -g @openai/codex"
fi

echo "== 3. C 실행기 빌드 =="
make -C "$MINI_DIR"

if [ "$RUN_TEST" -eq 1 ]; then
    echo "== 테스트 =="
    make -C "$MINI_DIR" test
fi

chmod +x "$MINI_DIR/agentdock"
if [ "$LINK" -eq 1 ]; then
    echo "== 4. 명령과 앱 바로가기 등록 =="
    mkdir -p "$HOME/.local/bin" "$APPS_DIR"
    ln -sf "$MINI_DIR/agentdock" "$LINK_FILE"
    echo "  명령: $LINK_FILE"
    cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=AgentDock Mini
Comment=여러 AI가 한 프로젝트를 충돌 없이 나눠 작업하게 하는 관리 도구
Exec="$MINI_DIR/agentdock"
Icon=$MINI_DIR/assets/agentdock.png
Terminal=false
Categories=Development;
StartupWMClass=agentdock-mini
EOF
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APPS_DIR" 2>/dev/null || true
    echo "  바로가기: $DESKTOP_FILE"
    case ":$PATH:" in
        *":$HOME/.local/bin:"*) ;;
        *) echo "  PATH 에 ~/.local/bin 이 없습니다. ~/.bashrc 에 다음 줄을 추가하세요:"
           echo '    export PATH="$HOME/.local/bin:$PATH"' ;;
    esac
fi

echo
echo "준비 완료."
echo "  앱으로:     시작 메뉴(또는 앱 목록)에서 'AgentDock Mini' 를 누르거나, 터미널에서 agentdock"
echo "  터미널로:   cd <내 프로젝트 폴더> && agentdock auto . \"할 일 1, 할 일 2\""
echo "  문제가 생기면 ~/.agentdock-mini/app.log 를 보세요."
[ "$ai" -eq 1 ] || exit 1
