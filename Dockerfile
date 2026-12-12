# Supply the same static Linux artifact used for the native installation.
FROM scratch
COPY ai-exporter /ai-exporter
USER 65532:65532
ENTRYPOINT ["/ai-exporter"]
CMD ["--help"]
