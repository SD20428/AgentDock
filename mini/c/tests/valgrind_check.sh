#!/bin/sh
# valgrind 가 설치돼 있으면 C 프로그램의 메모리 누수를 검사한다. 없으면 건너뛴다.
set -e
cd "$(dirname "$0")/../.."

if ! command -v valgrind >/dev/null 2>&1; then
    echo "valgrind 가 없어 누수 검사를 건너뜁니다 (설치: sudo apt install valgrind, 대체: make sanitize)"
    exit 0
fi

VG="valgrind --leak-check=full --errors-for-leak-kinds=all --error-exitcode=99 -q"

printf '@task t1\na.py\nb.py\n@task t2\na.py\n' | $VG ./bin/overlap >/dev/null
$VG ./bin/test_hashset >/dev/null
$VG ./bin/agentrun -- echo hello >/dev/null
$VG ./bin/agentrun -- no-such-command-agentdock >/dev/null || [ $? -eq 127 ]
echo "valgrind: 누수 없음"
