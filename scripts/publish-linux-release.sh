#!/usr/bin/env bash
set -euo pipefail

tag=${GITHUB_REF_NAME:?}
repo=${GITHUB_REPOSITORY:?}
commit=$(git rev-parse HEAD)
marker="<!-- xbn: linux release workflow $commit -->"
cd "${1:?artifact directory required}"
archives=("xbn-$tag-aarch64-unknown-linux-gnu.tar.gz"
          "xbn-$tag-x86_64-unknown-linux-gnu.tar.gz")
sha256sum "${archives[@]}" > SHA256SUMS
assets=("${archives[@]}" SHA256SUMS)

# Compare the current remote tag with the commit that produced the artifacts.
# Annotated tags have a peeled ref alongside the tag object.
verify_tag() {
    local refs remote_commit
    refs=$(git -c credential.helper= -c 'credential.helper=!gh auth git-credential' \
        ls-remote "$GITHUB_SERVER_URL/$repo.git" "$GITHUB_REF" "$GITHUB_REF^{}")
    remote_commit=$(awk -v ref="$GITHUB_REF" '
        $2 == ref { tag = $1 }
        $2 == ref "^{}" { peeled = $1 }
        END { print (peeled != "" ? peeled : tag) }
    ' <<< "$refs")
    if [[ "$remote_commit" != "$commit" ]]; then
        printf 'Tag %s no longer points to %s\n' "$tag" "$commit" >&2
        exit 1
    fi
}

verify_tag
# The public tag endpoint omits drafts. List releases with the write token.
releases=$(gh api --paginate --slurp "repos/$repo/releases?per_page=100")
release=$(jq -c --arg tag "$tag" '[.[][] | select(.tag_name == $tag)] |
    if length > 1 then error("multiple releases for " + $tag) else .[0] end' <<< "$releases")
if [[ "$release" != null ]]; then
    if [[ $(jq -r .draft <<< "$release") == false ]]; then
        printf 'Release %s is already published.\n' "$tag"
        exit 0
    fi
    # Resume only a draft created by this workflow for the same commit.
    if ! jq -e --arg marker "$marker" '(.body // "") | startswith($marker)' <<< "$release" > /dev/null; then
        printf 'Draft %s belongs to another publisher or commit.\n' "$tag" >&2
        exit 1
    fi
else
    gh release create "$tag" --repo "$repo" --verify-tag --draft \
        --target "$commit" --title "$tag" --notes "$marker" --generate-notes
fi

gh release upload "$tag" "${assets[@]}" --repo "$repo" --clobber
expected=$(printf '%s\n' "${assets[@]}" | sort)
actual=$(gh release view "$tag" --repo "$repo" --json isDraft,assets --jq '
    if .isDraft then
        .assets[] | if .state == "uploaded" then .name else error("incomplete asset: " + .name) end
    else
        error("expected a draft release")
    end
' | sort)
if [[ "$actual" != "$expected" ]]; then
    printf 'Draft %s does not contain the expected assets.\n' "$tag" >&2
    exit 1
fi
verify_tag
gh release edit "$tag" --repo "$repo" --verify-tag --draft=false
