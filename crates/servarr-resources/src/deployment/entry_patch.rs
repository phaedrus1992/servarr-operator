//! Init script that patches the image's `/entry.sh` so authorized_keys ownership is not reset (#849).

/// Shell script run by the SSH bastion init container. It fails when no known patch target is
/// found, so an image change is loud instead of a silent no-op.
///
/// Two lineages are supported: the older `entry.sh` chmods each key file to 600 and chowns it
/// to the login user, and the current one (panubo/sshd 1.10.0) chmods each file to 644. Both
/// reset what `copy-authorized-keys` just set, so both are neutralized (#849, #879).
pub(super) const ENTRY_PATCH_SCRIPT: &str = r#"#!/bin/sh
set -e
# Patch entry.sh to skip chown/chmod on authorized_keys (emptyDir, already set by copy-authorized-keys)
if [ -f /entry.sh ]; then
  patched=0
  if grep -qF 'chmod 600 "$f"' /entry.sh; then
    sed -i 's/chmod 600 "$f"/true/g' /entry.sh
    patched=1
  fi
  if grep -qF 'chmod 644 "${f}"' /entry.sh; then
    sed -i 's/\[ -w "${f}" \] && chmod 644 "${f}"/true/g' /entry.sh
    patched=1
  fi
  if grep -qF 'chown "$user:$user" "$f"' /entry.sh; then
    sed -i 's/chown "$user:$user" "$f"/true/g' /entry.sh
  fi
  # Fail when neither known chmod target is present. A silent no-op would leave the
  # ownership reset running, and the pattern list would drift from the image (#849).
  [ "$patched" = 1 ] || { echo "Error: /entry.sh has no known authorized_keys chmod line; update entry_patch.rs" >&2; exit 1; }
else
  # No entry.sh means the image does not run this chown path, so nothing needs patching (#849).
  echo "Warning: /entry.sh not found; skipping the authorized_keys ownership patch" >&2
fi
"#;

#[cfg(test)]
mod tests {
    use super::ENTRY_PATCH_SCRIPT;

    #[test]
    fn patches_both_image_lineages() {
        assert!(ENTRY_PATCH_SCRIPT.contains("chmod 600"));
        assert!(ENTRY_PATCH_SCRIPT.contains("chmod 644"));
    }

    #[test]
    fn fails_when_no_known_line_matches() {
        assert!(ENTRY_PATCH_SCRIPT.contains("has no known authorized_keys chmod line"));
    }
}
