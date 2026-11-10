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
    name = git(["config", "user.name"], cwd, check=False).stdout.strip()
    email = git(["config", "user.email"], cwd, check=False).stdout.strip()
    return bool(name and email)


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

def prepare_project(path, allow_init=False) -> str:
    """프로젝트 폴더를 확인하고 기준 브랜치 이름을 돌려준다.

    Git 저장소가 아니면 allow_init 일 때만 git init -b main 과 첫 커밋을 만든다.
    """
    path = Path(path).resolve()
    if not path.is_dir():
        raise GitError(f"폴더가 없습니다: {path}")

    root = repo_root(path)
    if root is not None and root != path:
        raise GitError(f"이 폴더는 다른 Git 저장소({root})의 하위 폴더입니다. 저장소 최상위 폴더를 등록하세요.")

    if root is None:
        if not allow_init:
            raise GitError("Git 저장소가 아닙니다. 새 저장소를 만들려면 --init 을 붙이세요.")
        git(["init", "-q", "-b", "main"], path)

    if not has_commit(path):
        if not allow_init:
            raise GitError("커밋이 하나도 없는 저장소입니다. 첫 커밋을 만들려면 --init 을 붙이세요.")
        make_initial_commit(path)

    return current_branch(path)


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


def merge_branch(project_path, base_branch, branch, message):
    """원본 저장소에서 branch 를 --no-ff 로 병합한다. 충돌이면 되돌리고 MergeConflict."""
    if current_branch(project_path) != base_branch:
        raise GitError(f"원본 저장소가 기준 브랜치({base_branch})에 있지 않습니다. "
                       f"먼저 git switch {base_branch} 를 실행하세요.")
    if not is_clean(project_path):
        raise GitError("원본 저장소에 커밋하지 않은 변경이 있어 병합하지 않습니다. 먼저 커밋하거나 정리하세요.")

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


def head_commit(path) -> str:
    return git(["rev-parse", "HEAD"], path).stdout.strip()
