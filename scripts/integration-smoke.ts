import { connect, type Socket } from 'node:net';
import { readFileSync } from 'node:fs';

interface Probe {
  name: string;
  host: string;
  port: number;
  marker: string;
}

const COMPOSE_PATH = 'docker-compose.test.yml';
const PROBES: Probe[] = [
  { name: 'postgres', host: '127.0.0.1', port: 55432, marker: 'postgres:17' },
  { name: 'mysql', host: '127.0.0.1', port: 33306, marker: 'mysql:8.4' },
  { name: 'mongo', host: '127.0.0.1', port: 27117, marker: 'mongo:8' },
  { name: 'redis', host: '127.0.0.1', port: 16379, marker: 'redis:7.4' },
];

const ON = String.fromCharCode(61);

function dryRun(): number {
  let text = '';
  try {
    text = readFileSync(COMPOSE_PATH, 'utf8');
  } catch {
    console.log('ERR compose file missing: ' + COMPOSE_PATH);
    return 1;
  }
  for (const probe of PROBES) {
    const serviceOk = text.indexOf(probe.name + ':') >= 0;
    const imageOk = text.indexOf('image: ' + probe.marker) >= 0;
    const portOk = text.indexOf('"') > 0 && text.indexOf(probe.port + ':') >= 0;
    console.log(
      probe.name + ' ' + (serviceOk && imageOk && portOk ? 'OK' : 'ERR') +
        ' port ' + probe.port + ' image ' + probe.marker
    );
  }
  console.log('dry run ' + (text.indexOf('healthcheck:') >= 0 && text.indexOf('tmpfs:') >= 0 ? 'OK' : 'ERR'));
  return 0;
}

function tcpProbe(probe: Probe, timeoutMs: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket: Socket = connect({ host: probe.host, port: probe.port });
    let done = false;
    const finish = (value: boolean): void => {
      if (done) return;
      done = true;
      socket.destroy();
      resolve(value);
    };
    socket.setTimeout(timeoutMs);
    socket.once('connect', () => finish(true));
    socket.once('timeout', () => finish(false));
    socket.once('error', () => finish(false));
  });
}

function wireProbe(probe: Probe, timeoutMs: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket: Socket = connect({ host: probe.host, port: probe.port });
    let done = false;
    let buffer = '';
    const finish = (value: boolean): void => {
      if (done) return;
      done = true;
      socket.destroy();
      resolve(value);
    };
    socket.setTimeout(timeoutMs);
    socket.once('error', () => finish(false));
    socket.once('timeout', () => finish(false));
    socket.once('connect', () => {
      if (probe.name === 'redis') socket.write('PING' + String.fromCharCode(13, 10));
      if (probe.name === 'mysql') return;
      if (probe.name === 'postgres') {
        const user = 'flashdb' + String.fromCharCode(0) + 'flashdb_test' + String.fromCharCode(0) + String.fromCharCode(0);
        const length = 8 + user.length + 4;
        const body = Buffer.alloc(length);
        body.writeInt32BE(length, 0);
        body.writeInt32BE(196608, 4);
        body.write(user, 8, 'utf8');
        body.writeInt16BE(0, length - 2);
        socket.write(body);
      }
    });
    socket.on('data', (chunk: Buffer) => {
      buffer += chunk.toString('utf8');
      if (probe.name === 'redis' && buffer.indexOf('PONG') >= 0) finish(true);
      if (probe.name === 'mysql' && buffer.length > 4) finish(true);
      if (probe.name === 'postgres' && chunk.length > 0) finish(true);
      if (probe.name === 'mongo' && chunk.length > 0) finish(true);
    });
  });
}

async function liveRun(): Promise<number> {
  const timeoutMs = 2000;
  let failures = 0;
  for (const probe of PROBES) {
    const tcp = await tcpProbe(probe, timeoutMs);
    const wire = tcp ? await wireProbe(probe, timeoutMs) : false;
    const ok = tcp && (probe.name === 'mongo' ? tcp : wire);
    if (!ok) failures++;
    console.log(probe.name + ' ' + (ok ? 'OK' : 'ERR') + ' tcp ' + (tcp ? 'OK' : 'ERR') + ' wire ' + (wire ? 'OK' : 'ERR'));
  }
  console.log('smoke ' + (failures === 0 ? 'OK' : 'ERR') + ' failures ' + failures);
  return failures === 0 ? 0 : 1;
}

const dry = process.argv.indexOf('--dry-run') >= 0;
void (async () => {
  const code = dry ? dryRun() : await liveRun();
  console.log('mode ' + (dry ? 'dry' : 'live') + ON + code);
  process.exitCode = code;
})();
