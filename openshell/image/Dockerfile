# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# One private runtime/toolchain dependency; native factory startup builds server source.
FROM registry.veoveo-system.svc.cluster.local:5000/veoveo/runtime-sim@sha256:a3225b559925b6bc79c2a8116281c6a2c2c9cf33440d34cd372eda21a92be005
ENV NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all \
    CARGO_HOME=/sandbox/.cargo CARGO_NET_GIT_FETCH_WITH_CLI=true
USER sandbox
WORKDIR /sandbox
