// payments sends over OTLP/HTTP, shop-api over gRPC, so the demo uses both transports.
// Your own OTEL_EXPORTER_OTLP_ENDPOINT or _PROTOCOL wins for both, so they always match.
const split = !process.env.OTEL_EXPORTER_OTLP_ENDPOINT && !process.env.OTEL_EXPORTER_OTLP_PROTOCOL;
const run = (service: string, port: number, protocol: string) =>
  Bun.spawn([process.execPath, "server.ts"], {
    stdio: ["inherit", "inherit", "inherit"],
    env: {
      ...process.env,
      ...(split ? { OTEL_EXPORTER_OTLP_PROTOCOL: protocol } : {}),
      SERVICE: service,
      PORT: String(port),
      OTEL_SERVICE_NAME: service,
    },
  });

const children = [run("payments", 3001, "http/protobuf"), run("shop-api", 3000, "grpc")];
const shutdown = () => {
  for (const c of children) c.kill("SIGTERM");
  setTimeout(() => process.exit(0), 1500);
};
process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);
