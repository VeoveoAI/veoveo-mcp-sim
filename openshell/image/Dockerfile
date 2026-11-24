# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# One private runtime/toolchain dependency; native factory startup builds server source.
FROM registry.veoveo-system.svc.cluster.local:5000/veoveo/runtime-sim@sha256:090a847655f0d0ea05bd88931cfb653f1d1a08c842b1196f31f110fb88c6f9ad
ENV NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all \
    CARGO_HOME=/sandbox/.cargo CARGO_NET_GIT_FETCH_WITH_CLI=true
USER sandbox
WORKDIR /sandbox
