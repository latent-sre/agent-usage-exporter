# Use the validated native tarball for the selected Linux platform.
FROM scratch
ARG TARGETARCH
ADD ai-exporter-linux-${TARGETARCH}.tar.gz /
USER 65532:65532
ENTRYPOINT ["/agent-usage-exporter"]
CMD ["--help"]
