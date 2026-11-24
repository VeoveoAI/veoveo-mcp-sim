# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# One private runtime/toolchain dependency; native factory startup builds server source.
FROM registry.veoveo-system.svc.cluster.local:5000/veoveo/runtime-sim@sha256:28b9a38ae1ee854bfc2d9ab05269633c6cf82bf4b50228d125448b07ff7af70c
ENV NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all \
    CARGO_HOME=/sandbox/.cargo CARGO_NET_GIT_FETCH_WITH_CLI=true
USER sandbox
WORKDIR /sandbox
