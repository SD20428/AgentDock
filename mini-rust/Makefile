# AgentDock Mini (Rust) 빌드 — cargo 를 부르는 얇은 껍데기
#   make          target/release/ 에 agentdock, agentrun, overlap 빌드
#   make cli      화면(egui) 없이 CLI 만 빌드
#   make test     Rust 테스트 + (mini/ 가 있으면) C 버전 통합 테스트를 Rust 실행기에 돌려 호환성 확인
#   make clean    빌드 결과 삭제
PYTHON ?= python3

all:
	cargo build --release

cli:
	cargo build --release --no-default-features

test:
	cargo test
	@if [ -d ../mini/c/tests ]; then \
		echo "== C 버전 통합 테스트를 Rust agentrun/overlap 에 실행 =="; \
		cargo build --bins && \
		AGENTRUN_BIN_DIR=$(CURDIR)/target/debug $(PYTHON) -m unittest discover -s ../mini/c/tests -p 'test_*.py'; \
	fi

clean:
	cargo clean

.PHONY: all cli test clean
