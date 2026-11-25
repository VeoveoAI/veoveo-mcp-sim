# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# One private runtime/toolchain dependency; native factory startup builds server source.
FROM registry.veoveo-system.svc.cluster.local:5000/veoveo/runtime-sim@sha256:f39008cef2dceab4144381d6bca9be327e59fc65538d81c9f3fe1d04e7b4e203
ENV NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all \
    CARGO_HOME=/sandbox/.cargo CARGO_NET_GIT_FETCH_WITH_CLI=true
USER sandbox
WORKDIR /sandbox
