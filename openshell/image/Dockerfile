# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# One private runtime/toolchain dependency; native factory startup builds server source.
FROM registry.veoveo-system.svc.cluster.local:5000/veoveo/runtime-sim@sha256:2d375e5f3fb339ce755acce7b421c687c40bdd90b37ebe6c8cc2cf860b6b0fd5
ENV NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all \
    CARGO_HOME=/sandbox/.cargo CARGO_NET_GIT_FETCH_WITH_CLI=true
USER sandbox
WORKDIR /sandbox
