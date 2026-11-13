"""Git 과 worktree 처리.

규칙
 - 모든 git 호출은 인자 배열로 한다(shell=True 금지).
 - reset --hard, clean, push --force 는 쓰지 않는다. worktree 도 force 없이 지운다.
 - 사용자 git 이름/이메일이 없으면 그 명령에만 -c user.name=... -c user.email=... 을 붙인다.
"""
import fnmatch
import re
import subprocess
from pathlib import Path

DEFAULT_GITIGNORE = "__pycache__/\n.venv/\nnode_modules/\n.env\n*.log\n"
SENSITIVE_PATTERNS = (".env", ".env.*", "*.pem", "*.key")
FALLBACK_IDENTITY = ["-c", "user.name=AgentDock-Mini", "-c", "user.email=mini@localhost"]


class GitError(Exception):
    """git 작업 실패. 메시지는 사용자에게 그대로 보여 준다."""


class MergeConflict(GitError):
    def __init__(self, files):
        self.files = files
        super().__init__("병합 충돌이 났습니다. 병합을 취소하고 원래 상태로 되돌렸습니다.\n"
                         "충돌 파일: " + ", ".join(files))


def git(args, cwd, check=True, identity=False):
    """git 명령을 실행하고 CompletedProcess 를 돌려준다."""
    cmd = ["git"]
    if identity and not has_identity(cwd):
        cmd += FALLBACK_IDENTITY
    cmd += list(args)
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True,
                          encoding="utf-8", errors="replace")
    if check and proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip()
        raise GitError(f"git {' '.join(args)} 실패: {detail}")
    return proc


def has_identity(cwd) -> bool:
    """user.name 과 user.email 이 모두 설정돼 있는지(git 호출 한 번으로 확인)."""
    out = git(["config", "--get-regexp", r"^user\.(name|email)$"], cwd, check=False).stdout
    keys = {k for k, _, v in (line.partition(" ") for line in out.splitlines()) if v.strip()}
    return {"user.name", "user.email"} <= keys


def is_sensitive(path) -> bool:
    name = Path(path).name
    return any(fnmatch.fnmatch(name, pat) for pat in SENSITIVE_PATTERNS)


def repo_root(path):
    """path 가 속한 저장소의 최상위 폴더. 저장소가 아니면 None."""
    proc = git(["rev-parse", "--show-toplevel"], path, check=False)
    if proc.returncode != 0:
        return None
    return Path(proc.stdout.strip()).resolve()


def has_commit(path) -> bool:
    return git(["rev-parse", "--verify", "-q", "HEAD"], path, check=False).returncode == 0


def current_branch(path) -> str:
    return git(["symbolic-ref", "--short", "HEAD"], path).stdout.strip()


def staged_files(path):
    out = git(["diff", "--cached", "--name-only", "-z"], path).stdout
    return [f for f in out.split("\0") if f]


def _unstage(path, files):
    """staging 만 되돌린다(작업 폴더의 파일은 그대로)."""
    if has_commit(path):
        git(["reset", "-q", "--", *files], path)
    else:
        git(["rm", "--cached", "-q", "-r", "--", *files], path)


# ---------- 프로젝트 등록 ----------

def prepare_project(path, allow_init=True) -> str:
    """프로젝트 폴더를 확인하고 기준 브랜치 이름을 돌려준다(ensure_repo 의 간단한 형태)."""
    return ensure_repo(path, allow_init=allow_init)[0]


def ensure_repo(path, allow_init=True):
    """프로젝트 폴더를 Git 저장소로 준비한다. (기준 브랜치, 새로 만들었는지)를 돌려준다.

    기본은 자동: Git 저장소가 아니면 git init -b main, 커밋이 없으면 현재 상태로 첫 커밋을 만든다.
    allow_init=False(CLI --no-init)이면 자동으로 만들지 않고 거부한다.
    다른 저장소의 하위 폴더이거나 비밀 정보일 수 있는 파일이 있으면 언제나 거부한다.
    """
    path = Path(path).resolve()
    if not path.is_dir():
        raise GitError(f"폴더가 없습니다: {path}")

    root = repo_root(path)
    if root is not None and root != path:
        raise GitError(f"이 폴더는 다른 Git 저장소({root})의 하위 폴더입니다. 저장소 최상위 폴더를 등록하세요.")

    created = False
    if root is None:
        if not allow_init:
            raise GitError("Git 저장소가 아닙니다. 자동으로 만들려면 --no-init 을 빼고 다시 실행하세요.")
        git(["init", "-q", "-b", "main"], path)
        created = True

    if not has_commit(path):
        if not allow_init:
            raise GitError("커밋이 하나도 없는 저장소입니다. 첫 커밋을 자동으로 만들려면 --no-init 을 빼세요.")
        make_initial_commit(path)  # 비밀 파일이 있으면 GitError (staging 은 되돌려 둔다)
        created = True

    return current_branch(path), created


def make_initial_commit(path):
    gitignore = path / ".gitignore"
    if not gitignore.exists():  # 기존 .gitignore 는 건드리지 않는다
        gitignore.write_text(DEFAULT_GITIGNORE, encoding="utf-8")

    git(["add", "-A"], path)
    staged = staged_files(path)
    secrets = [f for f in staged if is_sensitive(f)]
    if secrets:
        _unstage(path, staged)
        raise GitError("비밀 정보일 수 있는 파일이 있어 첫 커밋을 만들지 않았습니다: "
                       + ", ".join(secrets)
                       + "\n.gitignore 에 추가하거나 파일을 옮긴 뒤 다시 등록하세요.")
    if staged:
        git(["commit", "-q", "-m", "AgentDock Mini: 첫 커밋"], path, identity=True)
    else:
        git(["commit", "-q", "--allow-empty", "-m", "AgentDock Mini: 첫 커밋"], path, identity=True)


# ---------- 작업용 worktree ----------

def slugify(title, limit=30) -> str:
    """브랜치 이름에 쓸 수 있게 영문·숫자·하이픈만 남긴다."""
    slug = re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")
    return slug[:limit].strip("-") or "task"


def worktree_location(project_path, task_id) -> Path:
    """<상위폴더>/<프로젝트폴더이름>.worktrees/t<ID> — 원본 폴더 밖에 만든다."""
    project_path = Path(project_path).resolve()
    return project_path.parent / f"{project_path.name}.worktrees" / f"t{task_id}"


def create_worktree(project_path, base_branch, task_id, title):
    branch = f"mini/t{task_id}-{slugify(title)}"
    wt = worktree_location(project_path, task_id)
    if wt.exists():
        raise GitError(f"worktree 폴더가 이미 있습니다: {wt}")
    wt.parent.mkdir(parents=True, exist_ok=True)
    git(["worktree", "add", "-q", "-b", branch, str(wt), base_branch], project_path)
    return branch, wt


def commit_worktree(wt, message):
    """worktree 의 변경을 커밋한다. (커밋했는지, 경고 목록)을 돌려준다."""
    warnings = []
    git(["add", "-A"], wt)
    staged = staged_files(wt)
    secrets = [f for f in staged if is_sensitive(f)]
    if secrets:
        _unstage(wt, secrets)
        warnings.append("비밀 정보일 수 있는 파일은 커밋하지 않았습니다: " + ", ".join(secrets))
        staged = [f for f in staged if f not in secrets]
    if not staged:
        return False, warnings
    git(["commit", "-q", "-m", message], wt, identity=True)
    return True, warnings


def changed_files(project_path, base_branch, branch):
    out = git(["diff", "--name-only", "-z", f"{base_branch}...{branch}"], project_path).stdout
    return [f for f in out.split("\0") if f]


def diff_text(project_path, base_branch, branch) -> str:
    return git(["diff", f"{base_branch}...{branch}"], project_path).stdout


def remove_worktree(project_path, wt):
    """worktree 를 지운다(force 없이). 브랜치는 남긴다."""
    if not Path(wt).exists():
        git(["worktree", "prune"], project_path, check=False)
        return
    git(["worktree", "remove", str(wt)], project_path)


# ---------- 병합 ----------

def is_clean(project_path) -> bool:
    out = git(["status", "--porcelain", "--untracked-files=no"], project_path).stdout
    return out.strip() == ""


def _check_mergeable(project_path, base_branch):
    """원본이 기준 브랜치에 있고 커밋하지 않은 변경이 없는지 git status 한 번으로 확인한다."""
    out = git(["status", "--porcelain=v2", "--branch", "--untracked-files=no"], project_path).stdout
    head, dirty = None, False
    for line in out.splitlines():
        if line.startswith("# branch.head "):
            head = line[len("# branch.head "):]
        elif not line.startswith("#"):
            dirty = True
    if head != base_branch:
        raise GitError(f"원본 저장소가 기준 브랜치({base_branch})에 있지 않습니다. "
                       f"먼저 git switch {base_branch} 를 실행하세요.")
    if dirty:
        raise GitError("원본 저장소에 커밋하지 않은 변경이 있어 병합하지 않습니다. 먼저 커밋하거나 정리하세요.")


def merge_branch(project_path, base_branch, branch, message):
    """원본 저장소에서 branch 를 --no-ff 로 병합한다. 충돌이면 되돌리고 MergeConflict."""
    _check_mergeable(project_path, base_branch)

    proc = git(["merge", "--no-ff", "-m", message, branch], project_path, check=False, identity=True)
    if proc.returncode == 0:
        return
    conflicts = git(["diff", "--name-only", "--diff-filter=U"], project_path, check=False).stdout.split()
    merging = git(["rev-parse", "-q", "--verify", "MERGE_HEAD"], project_path, check=False).returncode == 0
    if merging:
        git(["merge", "--abort"], project_path)
    if conflicts:
        raise MergeConflict(conflicts)
    raise GitError("병합 실패: " + (proc.stderr or proc.stdout).strip())


def has_conflict_markers(text) -> bool:
    """줄 맨 앞에 충돌 표시(<<<<<<< 또는 >>>>>>>)가 있는지.

    '=======' 한 줄은 마크다운 제목 밑줄 등으로도 쓰이므로 이것만으로는 충돌로 보지 않는다.
    """
    return any(line.startswith(("<<<<<<<", ">>>>>>>")) for line in text.splitlines())


def unmerged_stages(project_path):
    """충돌 파일별로 있는 stage 번호 집합. {경로: {1, 2, 3}}  (1=공통 조상, 2=ours, 3=theirs)"""
    out = git(["ls-files", "-u", "-z"], project_path).stdout
    stages = {}
    for entry in out.split("\0"):
        if not entry:
            continue
        info, path = entry.split("\t", 1)
        stages.setdefault(path, set()).add(int(info.split()[2]))
    return stages


def _read_text_conflict(project_path, rel, stages):
    """resolver 에 넘길 수 있는 '내용 충돌'이면 파일 내용, 아니면 None.

    삭제·수정 충돌, 이름 바꾸기 충돌(어느 한쪽 stage 가 없음), 바이너리, 충돌 표시가 없는 파일은 제외한다.
    """
    if not {2, 3} <= stages:
        return None
    target = Path(project_path) / rel
    if not target.is_file() or target.is_symlink():
        return None
    data = target.read_bytes()
    if b"\0" in data:
        return None
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return None
    return text if has_conflict_markers(text) else None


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


# ---------- 정리 ----------

def branch_exists(project_path, branch) -> bool:
    return git(["rev-parse", "-q", "--verify", f"refs/heads/{branch}"], project_path,
               check=False).returncode == 0


def delete_branch(project_path, branch):
    """병합된 브랜치만 지운다(git branch -d, 안전 삭제). 병합 안 된 브랜치면 GitError."""
    if branch and branch_exists(project_path, branch):
        git(["branch", "-d", branch], project_path)


def cleanup_task(project_path, wt, branch, merged: bool) -> str:
    """사용이 끝난 작업을 정리하고 무엇을 했는지 한 문장으로 돌려준다.

    merged=True : worktree 와 브랜치를 모두 지운다(worktree remove 는 force 없이, branch -d 는 안전 삭제).
    merged=False: worktree 만 지우고 브랜치는 남긴다(거부·충돌·실패 — 사용자가 직접 볼 수 있게).
    """
    if wt:
        remove_worktree(project_path, wt)
        try:  # 마지막 worktree 였으면 비어 있는 <프로젝트>.worktrees 폴더도 지운다(비어 있을 때만 지워짐)
            Path(wt).parent.rmdir()
        except OSError:
            pass
    if merged:
        delete_branch(project_path, branch)
        return "worktree 와 브랜치를 정리했습니다."
    return f"worktree 를 정리했습니다(브랜치 {branch} 는 남김)." if branch else "worktree 를 정리했습니다."


def head_commit(path) -> str:
    return git(["rev-parse", "HEAD"], path).stdout.strip()
