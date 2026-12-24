# The read-only file server. A pod with no egress cannot install a package at
# start, so the image holds rsync and rrsync at one version.
FROM quay.io/panubo/sshd:1.10.0@sha256:6d54f749fe1817628528ad75a88ab368bb6b9b5a7ad0fe08e299560606a20672

# The upgrade takes the security fixes that the base image tag does not have.
RUN apk upgrade --no-cache && apk add --no-cache rsync=3.5.2-r1 rrsync=3.5.2-r1

COPY --chmod=0755 entry.sh /file-server-entry.sh
# The pod mounts each key file read-only. The base script then ends with no message,
# because its `[ -w ] && chmod` is false under `set -e`.
# The single quotes keep ${f} as text of the base script.
# hadolint ignore=SC2016
RUN old='[ -w "${f}" ] && chmod 644 "${f}"' \
 && grep -qF "$old" /entry.sh \
 && sed -i 's/\[ -w "${f}" \] \&\& chmod 644 "${f}"/if [ -w "${f}" ]; then chmod 644 "${f}"; fi/' /entry.sh \
 && ! grep -qF "$old" /entry.sh

ENTRYPOINT ["/file-server-entry.sh"]
# ENTRYPOINT drops the CMD of the base image.
CMD ["/usr/sbin/sshd", "-D", "-e", "-f", "/etc/ssh/sshd_config"]

# sshd starts as root, and then changes to the user who logs in.
# hadolint ignore=DL3002
USER 0
