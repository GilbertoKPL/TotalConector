#!/usr/bin/env bash
set -Eeuo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
root="$PWD"
binary="$root/totalconector-web"
version_file="$root/.totalconector-version"
work=''

log() { printf '[TotalConector] %s\n' "$*"; }

cleanup() {
    if [[ -n "$work" && "$work" == "$root"/.totalconector-build.* && -d "$work" ]]; then
        rm -rf -- "$work"
    fi
}

run_web() {
    cleanup
    work=''
    if [[ ! -x "$binary" ]]; then
        log 'Nenhum binário disponível. Corrija o erro acima e inicie novamente.'
        exit 1
    fi
    unset ACCESS_TOKEN USERNAME GIT_ASKPASS GIT_TERMINAL_PROMPT
    trap - EXIT INT TERM
    exec "$binary" --web
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

repo="${GIT_ADDRESS:-}"
branch="${BRANCH:-main}"
if [[ "$repo" =~ ^https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/?$ ]]; then
    github_path="${BASH_REMATCH[1]}/${BASH_REMATCH[2]%.git}"
    export LAUNCHER_DOWNLOAD_URL="${LAUNCHER_DOWNLOAD_URL:-https://github.com/$github_path/releases/latest/download/TotalConector.exe}"
else
    log 'Configure GIT_ADDRESS com a URL HTTPS do repositório no GitHub.'
    run_web
fi

if [[ -x "$binary" && "${AUTO_UPDATE:-1}" != 1 ]]; then
    log 'Atualização automática desativada. Iniciando a versão instalada.'
    run_web
fi

if ! git check-ref-format "refs/heads/$branch"; then
    log 'BRANCH inválida.'
    run_web
fi

work="$(mktemp -d "$root/.totalconector-build.XXXXXX")"
cat > "$work/askpass" <<'ASKPASS'
#!/usr/bin/env bash
case "$1" in
    *Username*) printf '%s\n' "${USERNAME:-x-access-token}" ;;
    *Password*) printf '%s\n' "${ACCESS_TOKEN:-}" ;;
    *) exit 1 ;;
esac
ASKPASS
chmod 700 "$work/askpass"

git_remote() {
    LC_ALL=C GIT_ASKPASS="$work/askpass" GIT_TERMINAL_PROMPT=0 \
        git -c credential.helper= "$@" 2> "$work/git-error"
}

if ! remote="$(git_remote ls-remote --exit-code "$repo" "refs/heads/$branch")"; then
    log 'Falha ao consultar o GitHub. Verifique rede, repositório, branch e permissão.'
    run_web
fi

sha="${remote%%$'\t'*}"
if [[ ! "$sha" =~ ^([0-9a-f]{40}|[0-9a-f]{64})$ ]]; then
    log 'Resposta inesperada do Git. Tentando usar a versão instalada.'
    run_web
fi

installed="$(cat "$version_file" 2>/dev/null || true)"
if [[ -x "$binary" && "$installed" == "$repo|$branch|$sha" ]]; then
    log 'Sem atualização. Iniciando a versão instalada.'
    run_web
fi

build_release() {
    log "Baixando a branch $branch..."
    git init -q "$work/repo" || return 1
    git_remote -C "$work/repo" fetch --quiet --depth=1 "$repo" "refs/heads/$branch" || return 1
    git -C "$work/repo" checkout --quiet --detach FETCH_HEAD || return 1
    sha="$(git -C "$work/repo" rev-parse HEAD)" || return 1
    log "Compilando $sha..."
    (
        cd -- "$work/repo" || exit 1
        unset ACCESS_TOKEN USERNAME GIT_ASKPASS GIT_TERMINAL_PROMPT
        export CARGO_HOME="$work/cargo" CARGO_TARGET_DIR="$work/target" CARGO_INCREMENTAL=0
        cargo build --locked --release --bin totalconector
    ) || return 1

    test -x "$work/target/release/totalconector" || return 1
    env -u ACCESS_TOKEN -u USERNAME "$work/target/release/totalconector" --check || return 1
    printf '%s|%s|%s\n' "$repo" "$branch" "$sha" > "$work/version" || return 1
    mv -f -- "$work/target/release/totalconector" "$binary" || return 1
    mv -f -- "$work/version" "$version_file" || return 1
}

if build_release; then
    log 'Atualização instalada.'
else
    log 'Não foi possível atualizar. Tentando usar a versão instalada.'
fi
run_web
