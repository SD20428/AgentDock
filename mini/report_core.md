# AgentDock Mini 핵심 사용자 정의 함수

## 개요와 설계 과정

**만든 것**: 여러 AI가 한 프로젝트를 동시에 고쳐도 서로의 파일을 덮어쓰지 않게 해 주는 관리 도구다.
사용자가 전체 작업을 입력하면 관리 AI가 하위 작업으로 나누고, 작업마다 따로 떨어진 폴더에서 동시에 실행한 뒤, 검토를 거쳐 하나씩 합친다.

**설계 과정**
1. **문제 정의**: AI 여러 개가 같은 폴더에서 일하면 같은 파일을 동시에 덮어쓴다. 합칠 때 충돌이 나면 원본이 반쯤 망가진 채로 남을 수 있다.
2. **해결 방향**: 문제를 단계별로 나눠, 단계마다 이를 맡는 함수를 하나씩 만들었다.

| 단계 | 생각한 방법 | 맡은 함수 |
| --- | --- | --- |
| 실행 중 | 작업마다 Git 브랜치와 폴더(worktree)를 따로 준다 → **격리** | `create_worktree` |
| 실행 시작 | 같은 작업을 두 곳에서 동시에 실행하지 않게 한다 | `claim_task` |
| 병렬 실행 | 동시 실행 개수에 한도를 둔다 | `run_queued` |
| 병합 | 충돌이 나면 해결하고, 해결하지 못하면 **원래대로 되돌린다** | `merge_with_resolver` |
| 충돌 해결 | 파일 전체가 아니라 **충돌 부분만** AI에게 맡긴다 | `resolve_conflict` |

3. **구현 언어**: 흐름 제어는 Python(표준 라이브러리만)으로, 프로세스 실행·감시(시간 초과 시 프로세스 그룹 전체 종료)는 C 실행기 `agentrun`으로 나눴다.

아래 코드는 실제 파일에서 그대로 복사했다. 코드 안 주석이 자세하므로 설명은 핵심만 적는다.

---

## 1. `create_worktree` — 작업마다 따로 떨어진 작업 공간 만들기 (`gitops.py`)

```python
def create_worktree(project_path, base_branch, task_id, title):
    branch = f"mini/t{task_id}-{slugify(title)}"
    wt = worktree_location(project_path, task_id)
    if wt.exists():
        raise GitError(f"worktree 폴더가 이미 있습니다: {wt}")
    wt.parent.mkdir(parents=True, exist_ok=True)
    git(["worktree", "add", "-q", "-b", branch, str(wt), base_branch], project_path)
    return branch, wt
```

**핵심 기능**
- 작업마다 브랜치 `mini/t<번호>-<제목>`과 폴더 `<프로젝트>.worktrees/t<번호>`를 새로 만든다.
- 폴더를 원본 **밖**에 두어 AI끼리, 그리고 AI와 원본이 같은 파일을 동시에 고치지 않게 한다.
- 폴더가 이미 있으면 덮어쓰지 않고 오류를 낸다.

---

## 2. `Database.claim_task` — 작업을 한 번만 가져가기 (`db.py`)

```python
def claim_task(self, task_id) -> bool:
    """대기 중인 작업을 '실행 중'으로 바꾼다. 다른 곳에서 먼저 가져갔으면 False."""
    cur = self._exec(
        "UPDATE tasks SET status = 'running', started_at = ?, reason = NULL"
        " WHERE id = ? AND status = 'queued'", (time.time(), int(task_id)))
    return cur.rowcount == 1
```

**설계**: 상태를 "확인한 뒤 바꾸면" 두 프로그램(예: GUI와 터미널)이 동시에 확인했을 때 같은 작업이 두 번 실행된다.
그래서 확인과 변경을 SQL 문장 하나(`WHERE status = 'queued'`)로 합쳐 **원자적으로** 처리했다.

**핵심 기능**: 바뀐 행이 1개면 내가 가져간 것(True), 0개면 이미 다른 곳에서 가져간 것(False)이다.

---

## 3. `Scheduler.run_queued` — 동시 실행 한도 안에서 병렬 실행 (`scheduler.py`)

```python
def run_queued(self, project_id=None, run_id=None):
    """대기 중인 작업을 모두 실행하고 끝날 때까지 기다린다(실행 중 추가된 작업도 이어서 실행).

    run_id=None 이면 단독 작업(task add 로 만든 것)만, 숫자면 그 전체 작업(run)의 하위 작업만 실행한다.
    관리 AI 흐름(pipeline)의 하위 작업은 병합까지 그 흐름이 맡으므로 일반 run 이 가져가지 않는다.
    """
    require_binary("agentrun")  # C 실행기가 없으면 아예 시작하지 않는다
    self.recover_stale()
    active = {}
    try:
        while True:
            with self._cond:
                for tid, th in list(active.items()):
                    if not th.is_alive():
                        del active[tid]
                queued = self.db.list_tasks(project_id, status="queued", run_id=run_id)
                for t in queued:
                    if len(active) >= self.parallel:
                        break
                    if not self.db.claim_task(t["id"]):
                        continue
                    th = threading.Thread(target=self._worker, args=(t["id"],),
                                          name=f"task-{t['id']}", daemon=True)
                    active[t["id"]] = th
                    th.start()
                if not active and not queued:
                    break
                self._cond.wait(timeout=0.5)
    finally:
        self._emit("finished", None, None)
```

**핵심 기능**
- 대기 중인 작업을 `claim_task`로 가져가 작업마다 스레드 하나를 띄운다. 이때 동시에 실행 중인 작업 수가 `parallel`을 넘지 않게 한다.
- 작업이 끝나면 `Condition`으로 알림을 받아 바로 다음 작업을 시작한다. 중간에 새로 추가된 작업도 이어서 실행한다.
- 실행 중인 작업과 대기 작업이 모두 없으면 끝난다.
- 실제 실행은 각 스레드가 C 실행기 `agentrun`을 거쳐 한다. `agentrun`은 시간이 초과되면 `kill(-pgid, SIGTERM)`으로 AI가 띄운 하위 프로세스까지 모두 끝낸다.

---

## 4. `merge_with_resolver` — 충돌을 해결하며 병합하고, 실패하면 되돌리기 (`gitops.py`)

```python
def merge_with_resolver(project_path, base_branch, branch, message, resolver) -> dict:
    """branch 를 --no-ff 로 병합하되, 충돌이 나면 resolver 로 파일별 해결을 시도한다.

    resolver(path, text) -> str | None : 충돌 표시가 든 파일 내용을 받아 해결한 전체 내용(불가면 None)
    반환 {"merged": bool, "resolved_files": [...], "unresolved_files": [...]}

    원본 저장소는 끝나면 언제나 '병합 전 상태' 또는 '정상 병합 커밋 상태' 둘 중 하나다.
    하나라도 해결하지 못하면(또는 resolver 가 예외를 내면) git merge --abort 로 완전히 되돌린다.
    """
    _check_mergeable(project_path, base_branch)

    result = {"merged": False, "resolved_files": [], "unresolved_files": []}
    proc = git(["merge", "--no-ff", "--no-commit", "-m", message, branch], project_path,
               check=False, identity=True)
    merging = git(["rev-parse", "-q", "--verify", "MERGE_HEAD"], project_path, check=False).returncode == 0
    if not merging:
        if proc.returncode == 0:  # 이미 최신(병합할 것이 없음)
            result["merged"] = True
            return result
        raise GitError("병합 실패: " + (proc.stderr or proc.stdout).strip())

    try:
        stages = unmerged_stages(project_path)
        resolved = {}
        for rel in sorted(stages):
            text = _read_text_conflict(project_path, rel, stages[rel])
            new = resolver(rel, text) if text is not None else None
            if not isinstance(new, str) or has_conflict_markers(new):
                result["unresolved_files"].append(rel)
            else:
                resolved[rel] = new
        if result["unresolved_files"]:
            git(["merge", "--abort"], project_path)
            return result

        for rel, new in resolved.items():
            (Path(project_path) / rel).write_bytes(new.encode("utf-8"))
        if resolved:
            git(["add", "--", *resolved], project_path)
            message += "\n\n관리 AI가 충돌 해결: " + ", ".join(resolved)
        git(["commit", "-q", "--no-verify", "-m", message], project_path, identity=True)
    except BaseException:
        # 어떤 실패에도 원본을 병합 전 상태로 되돌린다(Ctrl+C 포함)
        if git(["rev-parse", "-q", "--verify", "MERGE_HEAD"], project_path, check=False).returncode == 0:
            git(["merge", "--abort"], project_path, check=False)
        raise
    result["merged"] = True
    result["resolved_files"] = list(resolved)
    return result
```

**설계**: 병합이 끝났을 때 원본은 **"병합 전 상태"이거나 "정상 병합 상태"**, 둘 중 하나여야 한다는 규칙을 먼저 정했다.
`--no-commit`으로 병합을 멈춰 둔 채 충돌 파일을 모두 해결한 뒤에야 커밋한다. 하나라도 실패하면 `git merge --abort`로 되돌린다.

**핵심 기능**
1. 원본이 기준 브랜치에 있고 커밋하지 않은 변경이 없는지 먼저 확인한다(`_check_mergeable`).
2. 충돌 파일마다 `resolver`(관리 AI)에 해결을 맡긴다. 결과에 충돌 표시가 남아 있으면 해결하지 못한 것으로 본다.
3. 모두 해결되면 파일에 쓰고 커밋한다. 아니면 병합을 취소하고 해결하지 못한 파일 목록을 돌려준다. 그러면 사용자에게 알림이 간다.
4. `except BaseException`으로 Ctrl+C 같은 중단에도 원본을 되돌린다.

---

## 5. `resolve_conflict` — 충돌 부분만 AI에게 맡기기 (`manager.py`)

```python
def resolve_conflict(path: str, text: str, context: dict, manager: str = "mock"):
    """충돌 표시가 들어 있는 파일 내용 text 의 충돌 블록만 해결한 전체 내용을 돌려준다.

    충돌 블록마다 따로 AI에 묻고, 일반 구간은 AI에게 보내거나 다시 쓰게 하지 않는다.
    블록 하나라도 해결할 수 없거나, AI 호출이 실패하거나, 결과에 충돌 표시가 남으면 None
    (부분 해결 금지). 예외를 던지지 않는다.
    """
    try:
        return _resolve(path, text, context or {}, manager)
    except Exception:  # noqa: BLE001 - 약속: 실패는 None(사용자에게 알림)으로 처리
        return None


def _resolve(path, text, context, manager):
    if manager not in MANAGER_KINDS or not isinstance(text, str):
        return None
    if "\x00" in text or len(text) > CONFLICT_FILE_LIMIT:
        return None                    # 바이너리이거나 너무 큰 파일은 AI에 보내지 않는다
    segments = split_conflicts(text)
    if segments is None:
        return None
    resolutions = []
    for i, seg in enumerate(segments):
        if seg.kind != "conflict":
            continue
        before = segments[i - 1].text if i > 0 and segments[i - 1].kind == "text" else ""
        after = (segments[i + 1].text
                 if i + 1 < len(segments) and segments[i + 1].kind == "text" else "")
        data = {"request": "resolve", "path": path,
                "base_branch": context.get("base_branch", ""), "branch": context.get("branch", ""),
                "task_title": context.get("task_title", ""), "task_input": context.get("task_input", ""),
                "ours_label": seg.ours_label, "theirs_label": seg.theirs_label,
                "before": _context_lines(before, last=True), "ours": seg.ours,
                "base": seg.base, "theirs": seg.theirs, "after": _context_lines(after, last=False)}
        try:
            verdict, value = _ask_json(manager, _fill(RESOLVE_PROMPT, data), None,
                                       _clean_resolution)
        except ManagerError:
            return None
        if verdict != "resolved":
            return None
        resolutions.append(value)
    result = apply_resolutions(segments, resolutions)
    if has_conflict_markers(result):
        return None
    return result
```

**설계**: 파일 전체를 AI에게 다시 쓰게 하면 충돌과 상관없는 부분까지 바뀔 수 있다.
그래서 파일을 "일반 구간"과 "충돌 블록"으로 나누고(`split_conflicts`), 충돌 블록만 앞뒤 몇 줄과 함께 AI에게 보냈다.

**핵심 기능**
- 충돌 블록마다 관리 AI에게 따로 묻는다. AI는 JSON으로 답한다.
- 일반 구간은 원문을 그대로 두고, 해결된 블록만 끼워 넣는다(`apply_resolutions`).
- 블록 하나라도 해결하지 못하면 **부분 해결 없이 `None`**을 돌려준다. 그러면 4번 함수가 병합 전체를 되돌린다.
- 바이너리 파일이나 너무 큰 파일은 AI에게 보내지 않는다. 예외도 밖으로 던지지 않고 `None`으로 바꾼다.

---

## 정리: 함수들이 이어지는 흐름

```
전체 작업 입력 → 관리 AI 분할
   → create_worktree   작업마다 브랜치·폴더 격리
   → run_queued        claim_task 로 하나씩 가져가 한도 안에서 병렬 실행
   → merge_with_resolver  순서대로 병합
        └ 충돌 → resolve_conflict (충돌 블록만 AI 해결)
                  └ 실패 → git merge --abort, 원본 그대로, 사용자에게 알림
```
