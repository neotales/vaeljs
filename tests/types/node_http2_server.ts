import { EventEmitter } from "node:events";
import { createSecureServer, createServer } from "node:http2";

const server = createServer();
const emitter: EventEmitter = server;
emitter.removeAllListeners();
server.once("error", error => {
    const message: string = error.message;
    void message;
});
server.once("request", (req, res) => {
    const version: string = req.httpVersion;
    res.end(version);
});
server.listen({ port: 0 }, () => server.close());

const secure = createSecureServer({ allowHTTP1: true, ALPNProtocols: ["h2"] as const });
secure.once("error", error => {
    const message: string = error.message;
    void message;
});
secure.once("request", (req, res) => res.end(req.httpVersion));
secure.listen(0, () => secure.close());
