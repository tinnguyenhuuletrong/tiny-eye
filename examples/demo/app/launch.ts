// Starts both services of the demo shop, each with its own OTel service name and OTLP transport:
// payments sends over HTTP (protobuf), shop-api over gRPC. Set OTEL_EXPORTER_OTLP_PROTOCOL to
// send both over one transport.
const run = (service: string, port: number, protocol: string) =>
  Bun.spawn([process.execPath, "server.ts"], {
    stdio: ["inherit", "inherit", "inherit"],
    env: {
      OTEL_EXPORTER_OTLP_PROTOCOL: protocol,
      ...process.env,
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
