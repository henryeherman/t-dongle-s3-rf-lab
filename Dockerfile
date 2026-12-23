# Reproducible Zephyr v4.5.1 + Pigweed build container for LilyGO T-Dongle S3.
#
# Contains:
#   - Ubuntu 24.04 build toolchain (cmake, ninja, dtc, ccache, gperf, git)
#   - Zephyr SDK 1.0.0 minimal + xtensa-espressif_esp32s3_zephyr-elf toolchain
#   - Pre-built Python venv at /opt/venv with west, esptool, grpcio-tools/protobuf,
#     Pigweed RPC/console deps, pytest, and a modern /opt/venv/bin/protoc shim
#
# Build the image (from app/):
#   docker build -t tdongle-s3-builder .
#
# Or use the wrapper script from anywhere:
#   ./app/tools/docker-build.sh            # Build firmware -> build-docker/
#   ./app/tools/docker-build.sh --init     # Bootstrap west workspace from scratch
#   ./app/tools/docker-build.sh --flash    # Build + flash over USB-Serial/JTAG
FROM ubuntu:24.04

ARG DEBIAN_FRONTEND=noninteractive
ARG ZEPHYR_SDK_VERSION=1.0.0
ARG TOOLCHAIN=xtensa-espressif_esp32s3_zephyr-elf

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates \
      ccache \
      cmake \
      curl \
      device-tree-compiler \
      dfu-util \
      file \
      g++ \
      gcc \
      git \
      gperf \
      libffi-dev \
      libssl-dev \
      make \
      ninja-build \
      python3 \
      python3-pip \
      python3-venv \
      tar \
      wget \
      xz-utils \
    && rm -rf /var/lib/apt/lists/*

# Allow git (and west) to operate cleanly on bind-mounted host workspaces
# regardless of the container runtime UID/GID.
RUN git config --system --add safe.directory '*'

# Install Zephyr SDK minimal + ESP32-S3 Xtensa GNU toolchain only.
ENV ZEPHYR_SDK_INSTALL_DIR=/opt/zephyr-sdk-${ZEPHYR_SDK_VERSION}
RUN set -eux; \
    ARCH="$(uname -m)"; \
    TARBALL="zephyr-sdk-${ZEPHYR_SDK_VERSION}_linux-${ARCH}_minimal.tar.xz"; \
    curl -fL "https://github.com/zephyrproject-rtos/sdk-ng/releases/download/v${ZEPHYR_SDK_VERSION}/${TARBALL}" \
      -o "/tmp/${TARBALL}"; \
    tar -xf "/tmp/${TARBALL}" -C /opt; \
    rm -f "/tmp/${TARBALL}"; \
    cd "${ZEPHYR_SDK_INSTALL_DIR}"; \
    ./setup.sh -t "${TOOLCHAIN}" -c; \
    chmod -R a+rX "${ZEPHYR_SDK_INSTALL_DIR}"

# Create Python virtualenv with all Zephyr + Pigweed + host-tool packages and
# a protoc shim backed by grpc_tools.protoc (supports --experimental_editions).
ENV VIRTUAL_ENV=/opt/venv
ENV PW_PIGWEED_CIPD_INSTALL_DIR=/opt/venv
ENV PATH="${VIRTUAL_ENV}/bin:${PATH}"
COPY tools/requirements.txt /tmp/requirements.txt
RUN python3 -m venv "${VIRTUAL_ENV}" \
    && pip install --no-cache-dir --upgrade pip \
    && pip install --no-cache-dir -r /tmp/requirements.txt \
    && rm -f /tmp/requirements.txt \
    && printf '#!/opt/venv/bin/python3\nimport pathlib, sys\nimport grpc_tools\nfrom grpc_tools import protoc\n_inc = str(pathlib.Path(grpc_tools.__file__).resolve().parent / "_proto")\nsys.exit(protoc.main(["protoc", f"-I{_inc}", *sys.argv[1:]]))\n' \
       > "${VIRTUAL_ENV}/bin/protoc" \
    && chmod +x "${VIRTUAL_ENV}/bin/protoc" \
    && ln -sf "${VIRTUAL_ENV}/bin/protoc" /usr/local/bin/protoc \
    && ln -sf "${VIRTUAL_ENV}/bin/protoc" /usr/bin/protoc \
    && protoc --version \
    && chmod -R a+rX "${VIRTUAL_ENV}"

ENV ZEPHYR_BASE=/workspace/zephyr
ENV PW_ROOT=/workspace/modules/lib/pigweed
ENV CCACHE_DIR=/tmp/tdongle-home/.ccache
ENV HOME=/tmp/tdongle-home

WORKDIR /workspace
CMD ["west", "build", "--sysbuild", "-b", "tdongle_s3/esp32s3/procpu", "-d", "build-docker", "-p", "auto", "app"]
