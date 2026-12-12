#!/bin/sh
set -e
echo "installing into $(pwd) as $(id -u):$(id -g)"
cat > server.js <<'JS'
const readline = require('readline');
console.log('ready');
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  const cmd = line.trim();
  if (cmd === 'ping') console.log('pong');
  if (cmd === 'stop') { console.log('bye'); process.exit(0); }
  if (cmd === 'crash') { console.log('crashing'); process.exit(3); }
});
setInterval(() => {}, 1000);
JS
echo "version=1" > installed.txt
echo "install finished"
