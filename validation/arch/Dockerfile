# SPDX-License-Identifier: Apache-2.0
# Validation environment only: no host mounts, services, ports or image publishing.
FROM archlinux:base-devel@sha256:0ccc8b2e55c0c26a6e501e892cc6b1cdea7cfdf77e432941320148b4dabd2bff

# These changes affect only this disposable image. Running this build requires
# approval for starting Docker and installing prerequisites inside the container.
RUN pacman -Syu --noconfirm --needed rust python git \
    && useradd --create-home --uid 10001 --shell /bin/bash waffle

WORKDIR /home/waffle/source
RUN chown 10001:10001 /home/waffle/source
COPY --chown=10001:10001 . .
USER 10001:10001

CMD ["python", "scripts/validate_arch.py"]
