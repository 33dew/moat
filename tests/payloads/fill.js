const fs = require('fs');
const readline = require('readline');

const NAZWA_PLIKU = 'chuj.bin';
const ROZMIAR_DOCELOWY_W_MB = 2048;
const ROZMIAR_BUFORA_W_BAJTACH = 1024 * 1024 * 2;

const rozmiarDocelowyWBajtach = ROZMIAR_DOCELOWY_W_MB * 1024 * 1024;
let zapisaneBajty = 0;
let czasPoczatkowy = Date.now();
const szerokoscPaska = 40;

function rysujPostep() {
  const postepProcentowy = (zapisaneBajty / rozmiarDocelowyWBajtach) * 100;
  const zapisaneMB = (zapisaneBajty / (1024 * 1024)).toFixed(2);
  const czas = (Date.now() - czasPoczatkowy) / 1000;
  const predkosc = czas > 0 ? (zapisaneBajty / (1024 * 1024)) / czas : 0;
  const pelne = Math.floor((postepProcentowy / 100) * szerokoscPaska);
  const pasek = '█'.repeat(pelne) + '░'.repeat(szerokoscPaska - pelne);
  readline.clearLine(process.stdout, 0);
  readline.cursorTo(process.stdout, 0);
  process.stdout.write(`[${pasek}] ${postepProcentowy.toFixed(2)}% | ${zapisaneMB}/${ROZMIAR_DOCELOWY_W_MB} MB | ${predkosc.toFixed(2)} MB/s`);
}

const strumienZapisu = fs.createWriteStream(NAZWA_PLIKU, { flags: 'wx' });

strumienZapisu.on('error', (err) => {
  console.error(`\nBLAD ZAPISU: ${err.code} po ${(zapisaneBajty / 1048576).toFixed(0)} MB`);
  process.exit(1);
});

strumienZapisu.on('finish', () => {
  console.log(`\nZAPISANO CALOSC: ${ROZMIAR_DOCELOWY_W_MB} MB`);
});

const losowyBufor = Buffer.allocUnsafe(ROZMIAR_BUFORA_W_BAJTACH);
for (let i = 0; i < losowyBufor.length; i++) {
  losowyBufor[i] = Math.floor(Math.random() * 256);
}

function wypelnijPlik() {
  if (zapisaneBajty >= rozmiarDocelowyWBajtach) {
    strumienZapisu.end();
    return;
  }
  const bajtyDoZapisu = Math.min(ROZMIAR_BUFORA_W_BAJTACH, rozmiarDocelowyWBajtach - zapisaneBajty);
  const zapisano = strumienZapisu.write(losowyBufor.slice(0, bajtyDoZapisu));
  zapisaneBajty += bajtyDoZapisu;
  rysujPostep();
  if (zapisano) {
    setImmediate(wypelnijPlik);
  } else {
    strumienZapisu.once('drain', wypelnijPlik);
  }
}

wypelnijPlik();
