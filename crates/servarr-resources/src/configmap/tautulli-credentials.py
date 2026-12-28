"""Write the admin login of the Secret into the config.ini of Tautulli (#1173).

Tautulli has no API call that sets its login. It reads the login from config.ini, where the
password is a hash that its own `hashing_passwords` module makes.
"""

import os
import stat
import sys
import tempfile
from collections.abc import Callable
from types import ModuleType

# Where the linuxserver image and the official image keep the libraries of Tautulli.
LIBRARIES = ("/app/tautulli/lib", "/app/lib")

CONFIG = os.environ.get("TAUTULLI_CONFIG", "/config/config.ini")


def quote(value: str) -> str:
    """The value as config.ini holds it. A comma makes a list and `#` starts a comment."""
    if value == value.strip() and not any(char in value for char in "\"'#,"):
        return value
    for mark in "\"'":
        if mark not in value:
            return f"{mark}{value}{mark}"
    sys.exit("tautulli-credentials: the user name cannot hold both kinds of quote")


def unquote(value: str) -> str:
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        return value[1:-1]
    return value


def general_section(lines: list[str]) -> tuple[int, int]:
    """The first and the last line of [General], which is added when it is missing."""
    if "[General]" not in [line.strip() for line in lines]:
        lines.append("[General]")
    start = [line.strip() for line in lines].index("[General]") + 1
    end = start
    while end < len(lines) and not lines[end].startswith("["):
        end += 1
    return start, end


def key_of(line: str) -> str:
    return line.partition("=")[0].strip()


def holds_login(
    values: dict[str, str],
    username: str,
    password: str,
    check_hash: Callable[[str, str], bool],
) -> bool:
    # Tautulli can save the name with other quotes than the script writes.
    if unquote(values.get("http_username", "")) != username:
        return False
    if values.get("http_hashed_password") != "1":
        return False
    try:
        return check_hash(password, unquote(values.get("http_password", "")))
    except (ValueError, AssertionError):
        return False


def load_hashes() -> ModuleType | None:
    """The hash functions of Tautulli, or None when the image keeps them elsewhere."""
    chosen = os.environ.get("TAUTULLI_LIB")
    for library in (chosen,) if chosen else LIBRARIES:
        if os.path.isfile(os.path.join(library, "hashing_passwords.py")):
            sys.path.insert(0, library)
            # The module is part of the Tautulli image, not of this repo.
            import hashing_passwords  # ty: ignore[unresolved-import]

            return hashing_passwords
    return None


def replace_file(lines: list[str], mode: int) -> None:
    """Write the file in one step, so a stopped container leaves no cut file."""
    handle_number, temporary = tempfile.mkstemp(
        dir=os.path.dirname(CONFIG) or ".", prefix="config.ini."
    )
    try:
        with os.fdopen(handle_number, "w", encoding="utf-8") as handle:
            handle.write("\n".join(lines) + "\n")
        os.chmod(temporary, mode)
        os.replace(temporary, CONFIG)
    except BaseException:
        os.unlink(temporary)
        raise


def main() -> None:
    username = os.environ.get("TAUTULLI_USERNAME", "")
    password = os.environ.get("TAUTULLI_PASSWORD", "")
    if not username or not password:
        sys.exit(
            "tautulli-credentials: the admin Secret holds no user name or no password"
        )
    if "\n" in username or "\r" in username:
        sys.exit("tautulli-credentials: the user name must be one line of text")

    hashes = load_hashes()
    if hashes is None:
        # A start with no login leaves Tautulli open to each client that reaches it.
        sys.exit(
            "tautulli-credentials: this image holds no hashing_passwords module, so the "
            "login cannot be written. Use the linuxserver/tautulli image or the official "
            "Tautulli image, or remove adminCredentials"
        )

    lines: list[str] = []
    mode = 0o600
    if os.path.exists(CONFIG):
        with open(CONFIG, encoding="utf-8") as handle:
            lines = handle.read().splitlines()
        mode = stat.S_IMODE(os.stat(CONFIG).st_mode)

    start, end = general_section(lines)
    values = {key_of(line): line.partition("=")[2].strip() for line in lines[start:end]}
    if holds_login(values, username, password, hashes.check_hash):
        return

    wanted = {
        "http_username": quote(username),
        "http_password": hashes.make_hash(password),
        "http_hash_password": "1",
        "http_hashed_password": "1",
        # An empty value removes the notice about a generated password.
        "http_generated_password": '""',
    }
    kept = [line for line in lines[start:end] if key_of(line) not in wanted]
    lines[start:end] = [f"{key} = {value}" for key, value in wanted.items()] + kept

    replace_file(lines, mode)
    print(f"tautulli-credentials: wrote the login to {CONFIG}")


if __name__ == "__main__":
    main()
