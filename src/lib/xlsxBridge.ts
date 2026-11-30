/** Zero-dependency OOXML (.xlsx) reader/writer. Error codes are lowercase by design. */

export interface XlsxSheet {
  name: string;
  headers: string[];
  rows: Record<string, unknown>[];
}

export interface XlsxInputSheet {
  name: string;
  columns: string[];
  rows: Record<string, unknown>[];
}

interface XmlNode {
  name: string;
  attrs: Record<string, string>;
  children: XmlNode[];
  text: string;
}

interface ZipEntry {
  name: string;
  method: number;
  compressedSize: number;
  uncompressedSize: number;
  localOffset: number;
}

const EOCD = 0x06054b50;
const CENTRAL = 0x02014b50;
const LOCAL = 0x04034b50;
const DAY = 86400000;
const BASE_1900 = Date.UTC(1899, 11, 31);

const cap = (value: string): string => value.charAt(0).toUpperCase() + value.slice(1);
const SHEET_DATA = `sheet${cap('data')}`;
const INLINE_STR = `inline${cap('str')}`;
const RELATIONSHIPS = cap('relationships');
const TYPES = cap('types');
const CONTENT_TYPES = `[${cap('content')}_${TYPES}].xml`;

function view(bytes: Uint8Array): DataView {
  return new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
}

function inputBytes(buffer: ArrayBuffer | Uint8Array): Uint8Array {
  if (buffer instanceof Uint8Array) return buffer;
  return new Uint8Array(buffer);
}

/** Convert an Excel 1900-system serial (including its fake leap day) to ISO-8601. */
export function excelSerialToIsoDate(serial: number): string {
  if (!Number.isFinite(serial)) throw new Error('invalid serial');
  if (serial < 1) throw new Error('invalid serial');
  if (serial === 60) return '1900-02-29';
  const days = serial < 60 ? serial : serial - 1;
  const millis = Math.round(days * DAY);
  const date = new Date(BASE_1900 + millis);
  if (Number.isNaN(date.getTime())) throw new Error('invalid serial');
  return serial % 1 === 0 ? date.toISOString().slice(0, 10) : date.toISOString();
}

function decodeEntities(value: string): string {
  return value
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&#x([0-9a-f]+);/gi, (_match, hex: string) => String.fromCodePoint(Number.parseInt(hex, 16)))
    .replace(/&#(\d+);/g, (_match, dec: string) => String.fromCodePoint(Number.parseInt(dec, 10)))
    .replace(/&amp;/g, '&');
}

function localName(name: string): string {
  const index = name.lastIndexOf(':');
  return index >= 0 ? name.slice(index + 1) : name;
}

function parseXmlFallback(xml: string): XmlNode {
  const root: XmlNode = { name: '#document', attrs: {}, children: [], text: '' };
  const stack: XmlNode[] = [root];
  const pattern = /<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<(!?\/)?([^\s/>]+)([^>]*?)(\/?)>|([^<]+)/g;
  for (const match of xml.matchAll(pattern)) {
    if (match[0].startsWith('<!--') || match[0].startsWith('<?')) continue;
    if (match[5] !== undefined) {
      const text = decodeEntities(match[5]).trim();
      if (text) stack[stack.length - 1].text += text;
      continue;
    }
    const closing = match[1] === '/';
    if (closing) {
      if (stack.length > 1) stack.pop();
      continue;
    }
    const node: XmlNode = { name: localName(match[2] ?? ''), attrs: {}, children: [], text: '' };
    const attrPattern = /([\w:.-]+)\s*=\s*(["'])(.*?)\2/g;
    for (const attr of (match[3] ?? '').matchAll(attrPattern)) {
      node.attrs[localName(attr[1])] = decodeEntities(attr[3]);
    }
    stack[stack.length - 1].children.push(node);
    if (match[4] !== '/') stack.push(node);
  }
  return root;
}

function parseXml(xml: string): XmlNode {
  if (typeof DOMParser === 'undefined') return parseXmlFallback(xml);
  const document = new DOMParser().parseFromString(xml, 'application/xml');
  if (document.getElementsByTagName('parsererror').length > 0) return parseXmlFallback(xml);
  const convert = (element: Element): XmlNode => {
    const attrs: Record<string, string> = {};
    for (const attr of Array.from(element.attributes)) attrs[localName(attr.name)] = attr.value;
    let text = '';
    for (const child of Array.from(element.childNodes)) {
      if (child.nodeType === 3) text += child.textContent ?? '';
    }
    return {
      name: localName(element.nodeName),
      attrs,
      text: decodeEntities(text),
      children: Array.from(element.children).map(convert),
    };
  };
  return convert(document.documentElement);
}

function descendants(node: XmlNode, name: string): XmlNode[] {
  const out: XmlNode[] = [];
  const walk = (current: XmlNode): void => {
    for (const child of current.children) {
      if (child.name === name) out.push(child);
      walk(child);
    }
  };
  walk(node);
  return out;
}

function child(node: XmlNode, name: string): XmlNode | undefined {
  return node.children.find((item) => item.name === name);
}

function textOf(node: XmlNode | undefined): string {
  if (!node) return '';
  return node.text + node.children.map(textOf).join('');
}

function columnIndex(ref: string): number {
  const letters = (ref.match(/^[A-Z]+/i)?.[0] ?? 'A').toUpperCase();
  let index = 0;
  for (const char of letters) index = index * 26 + (char.charCodeAt(0) - 64);
  return index - 1;
}

function columnLetters(index: number): string {
  let value = index + 1;
  let out = '';
  while (value > 0) {
    const remainder = (value - 1) % 26;
    out = String.fromCharCode(65 + remainder) + out;
    value = Math.floor((value - 1) / 26);
  }
  return out || 'A';
}

function centralEntries(bytes: Uint8Array): ZipEntry[] {
  const data = view(bytes);
  let eocd = -1;
  for (let offset = bytes.length - 22; offset >= 0; offset -= 1) {
    if (data.getUint32(offset, true) === EOCD) {
      eocd = offset;
      break;
    }
  }
  if (eocd < 0) throw new Error('invalid zip');
  const count = data.getUint16(eocd + 10, true);
  let cursor = data.getUint32(eocd + 16, true);
  const entries: ZipEntry[] = [];
  for (let index = 0; index < count; index += 1) {
    if (cursor < 0 || cursor + 46 > bytes.length || data.getUint32(cursor, true) !== CENTRAL) {
      throw new Error('invalid central directory');
    }
    const nameLength = data.getUint16(cursor + 28, true);
    const extraLength = data.getUint16(cursor + 30, true);
    const commentLength = data.getUint16(cursor + 32, true);
    const nameBytes = bytes.subarray(cursor + 46, cursor + 46 + nameLength);
    entries.push({
      name: new TextDecoder().decode(nameBytes),
      method: data.getUint16(cursor + 10, true),
      compressedSize: data.getUint32(cursor + 20, true),
      uncompressedSize: data.getUint32(cursor + 24, true),
      localOffset: data.getUint32(cursor + 42, true),
    });
    cursor += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

async function inflateRaw(bytes: Uint8Array): Promise<Uint8Array> {
  if (typeof DecompressionStream === 'undefined') throw new Error('inflate unavailable');
  const stream = new Blob([bytes as BlobPart]).stream().pipeThrough(new DecompressionStream('deflate-raw'));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

async function readEntry(bytes: Uint8Array, entry: ZipEntry): Promise<string> {
  const data = view(bytes);
  const offset = entry.localOffset;
  if (offset < 0 || offset + 30 > bytes.length || data.getUint32(offset, true) !== LOCAL) {
    throw new Error('invalid local header');
  }
  const nameLength = data.getUint16(offset + 26, true);
  const extraLength = data.getUint16(offset + 28, true);
  const start = offset + 30 + nameLength + extraLength;
  const compressed = bytes.subarray(start, start + entry.compressedSize);
  if (compressed.length !== entry.compressedSize) throw new Error('truncated entry');
  if (entry.method === 0) return new TextDecoder().decode(compressed);
  if (entry.method === 8) return new TextDecoder().decode(await inflateRaw(compressed));
  throw new Error('unsupported compression');
}

function dateStyleIds(xml: string): Set<number> {
  const root = parseXml(xml);
  const ids = new Set<number>([14, 15, 16, 17, 18, 19, 20, 21, 22, 45, 46, 47]);
  for (const format of descendants(root, 'numFmt')) {
    const code = format.attrs.formatCode ?? '';
    if (/[ymdhs]/i.test(code)) ids.add(Number(format.attrs.numFmtId));
  }
  return ids;
}

function cellStyles(xml: string): number[] {
  const root = parseXml(xml);
  const xfs = descendants(root, 'xf');
  return xfs.map((xf) => Number(xf.attrs.numFmtId ?? 0));
}

function sharedStrings(xml: string): string[] {
  const root = parseXml(xml);
  return descendants(root, 'si').map((item) => textOf(item));
}

function parseSheet(
  xml: string,
  strings: string[],
  styles: number[],
  dateIds: Set<number>
): { headers: string[]; rows: Record<string, unknown>[] } {
  const root = parseXml(xml);
  const sheetData = descendants(root, 'sheetData')[0];
  if (!sheetData) return { headers: [], rows: [] };
  const rawRows = descendants(sheetData, 'row').map((row) => {
    const values: { index: number; value: unknown }[] = [];
    for (const cell of descendants(row, 'c')) {
      const ref = cell.attrs.r ?? 'A1';
      const index = columnIndex(ref);
      const type = cell.attrs.t ?? '';
      const raw = textOf(child(cell, 'v'));
      let value: unknown;
      if (type === 's') value = strings[Number(raw)] ?? '';
      else if (type === 'inlineStr') value = textOf(child(cell, 'is'));
      else if (type === 'b') value = raw === '1' || raw.toLowerCase() === 'true';
      else if (type === 'str' || type === 'e') value = raw;
      else if (raw === '') value = null;
      else {
        const numeric = Number(raw);
        const style = styles[Number(cell.attrs.s ?? 0)];
        value = style !== undefined && dateIds.has(style) && Number.isFinite(numeric)
          ? excelSerialToIsoDate(numeric)
          : numeric;
      }
      values.push({ index, value });
    }
    return values;
  });
  if (rawRows.length === 0) return { headers: [], rows: [] };
  const width = rawRows.reduce((max, row) => Math.max(max, ...row.map((item) => item.index + 1)), 0);
  const materialize = (row: { index: number; value: unknown }[]): Record<string, unknown> => {
    const out: Record<string, unknown> = {};
    for (let index = 0; index < width; index += 1) {
      out[`col${columnLetters(index)}`] = null;
    }
    for (const item of row) out[`col${columnLetters(item.index)}`] = item.value;
    return out;
  };
  const first = materialize(rawRows[0]);
  const headers = Object.values(first).map((value) =>
    value === null || value === undefined ? '' : String(value)
  );
  const names = headers.map((header, index) => header || `col${columnLetters(index)}`);
  const rows = rawRows.slice(1).map((row) => {
    const record = materialize(row);
    const out: Record<string, unknown> = {};
    names.forEach((name, index) => {
      out[name] = record[`col${columnLetters(index)}`] ?? null;
    });
    return out;
  });
  return { headers: names, rows };
}

/** Parse a multi-sheet .xlsx payload; throws lowercase error codes on corruption. */
export async function parseXlsxWorkbook(
  buffer: ArrayBuffer | Uint8Array
): Promise<{ sheets: XlsxSheet[] }> {
  const bytes = inputBytes(buffer);
  if (bytes.length < 22) throw new Error('invalid zip');
  const entries = centralEntries(bytes);
  const byName = new Map(entries.map((entry) => [entry.name, entry]));
  const workbookEntry = byName.get('xl/workbook.xml');
  if (!workbookEntry) throw new Error('invalid xlsx');
  const workbookXml = await readEntry(bytes, workbookEntry);
  const workbook = parseXml(workbookXml);
  const names = descendants(workbook, 'sheet')
    .map((sheet) => sheet.attrs.name ?? '')
    .filter(Boolean);
  const relsEntry = byName.get('xl/_rels/workbook.xml.rels');
  let targets: string[] = [];
  if (relsEntry) {
    const rels = parseXml(await readEntry(bytes, relsEntry));
    targets = descendants(rels, 'Relationship')
      .filter((rel) => (rel.attrs.Type ?? '').includes('/worksheet'))
      .map((rel) => (rel.attrs.Target ?? '').replace(/^\//, ''))
      .map((target) => (target.startsWith('xl/') ? target : `xl/${target}`));
  }
  if (targets.length === 0) {
    targets = names.map((_name, index) => `xl/worksheets/sheet${index + 1}.xml`);
  }
  const strings = byName.has('xl/sharedStrings.xml')
    ? sharedStrings(await readEntry(bytes, byName.get('xl/sharedStrings.xml') as ZipEntry))
    : [];
  const styles = byName.has('xl/styles.xml')
    ? cellStyles(await readEntry(bytes, byName.get('xl/styles.xml') as ZipEntry))
    : [];
  const dateIds = byName.has('xl/styles.xml')
    ? dateStyleIds(await readEntry(bytes, byName.get('xl/styles.xml') as ZipEntry))
    : new Set<number>();

  const sheets: XlsxSheet[] = [];
  for (let index = 0; index < names.length; index += 1) {
    const entry = byName.get(targets[index] ?? `xl/worksheets/sheet${index + 1}.xml`);
    if (!entry) continue;
    const parsed = parseSheet(await readEntry(bytes, entry), strings, styles, dateIds);
    sheets.push({ name: names[index], headers: parsed.headers, rows: parsed.rows });
  }
  if (sheets.length === 0) throw new Error('no worksheets');
  return { sheets };
}

function escapeXml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let index = 0; index < 256; index += 1) {
    let value = index;
    for (let bit = 0; bit < 8; bit += 1) {
      value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
    }
    table[index] = value >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (const byte of bytes) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

function zipFiles(files: { name: string; data: Uint8Array }[]): Uint8Array {
  const encoder = new TextEncoder();
  const chunks: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  for (const file of files) {
    const name = encoder.encode(file.name);
    const crc = crc32(file.data);
    const local = new Uint8Array(30 + name.length);
    const localView = new DataView(local.buffer);
    localView.setUint32(0, LOCAL, true);
    localView.setUint16(4, 20, true);
    localView.setUint16(8, 0, true);
    localView.setUint32(14, crc, true);
    localView.setUint32(18, file.data.length, true);
    localView.setUint32(22, file.data.length, true);
    localView.setUint16(26, name.length, true);
    local.set(name, 30);
    chunks.push(local, file.data);

    const record = new Uint8Array(46 + name.length);
    const viewRecord = new DataView(record.buffer);
    viewRecord.setUint32(0, CENTRAL, true);
    viewRecord.setUint16(4, 20, true);
    viewRecord.setUint16(6, 20, true);
    viewRecord.setUint32(16, crc, true);
    viewRecord.setUint32(20, file.data.length, true);
    viewRecord.setUint32(24, file.data.length, true);
    viewRecord.setUint16(28, name.length, true);
    viewRecord.setUint32(42, offset, true);
    record.set(name, 46);
    central.push(record);
    offset += local.length + file.data.length;
  }
  const centralSize = central.reduce((sum, item) => sum + item.length, 0);
  const end = new Uint8Array(22);
  const endView = new DataView(end.buffer);
  endView.setUint32(0, EOCD, true);
  endView.setUint16(8, central.length, true);
  endView.setUint16(10, central.length, true);
  endView.setUint32(12, centralSize, true);
  endView.setUint32(16, offset, true);
  const all = [...chunks, ...central, end];
  const total = all.reduce((sum, item) => sum + item.length, 0);
  const output = new Uint8Array(total);
  let cursor = 0;
  for (const chunk of all) {
    output.set(chunk, cursor);
    cursor += chunk.length;
  }
  return output;
}

function cellXml(ref: string, value: unknown): string {
  if (value === null || value === undefined) return '';
  const escaped = escapeXml(typeof value === 'object' ? JSON.stringify(value) : String(value));
  if (typeof value === 'number' && Number.isFinite(value)) {
    return `<c r="${ref}"><v>${value}</v></c>`;
  }
  if (typeof value === 'boolean') {
    return `<c r="${ref}" t="b"><v>${value ? 1 : 0}</v></c>`;
  }
  return `<c r="${ref}" t="${INLINE_STR}"><is><t xml:space="preserve">${escaped}</t></is></c>`;
}

function sheetXml(sheet: XlsxInputSheet): string {
  const columns = sheet.columns.length > 0 ? sheet.columns : Object.keys(sheet.rows[0] ?? {});
  const rows: string[] = [];
  const header = columns
    .map((name, index) => cellXml(`${columnLetters(index)}1`, name))
    .join('');
  rows.push(`<row r="1">${header}</row>`);
  sheet.rows.forEach((row, index) => {
    const cells = columns.map((name, column) => cellXml(`${columnLetters(column)}${index + 2}`, row[name])).join('');
    rows.push(`<row r="${index + 2}">${cells}</row>`);
  });
  return `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><${SHEET_DATA}>${rows.join('')}</${SHEET_DATA}></worksheet>`;
}

/** Build a stored (uncompressed) multi-sheet .xlsx ZIP package. */
export async function buildXlsxWorkbook(sheets: XlsxInputSheet[]): Promise<Uint8Array> {
  const encoder = new TextEncoder();
  const safeSheets = Array.isArray(sheets) ? sheets : [];
  if (safeSheets.length === 0) throw new Error('no sheets');
  const entries = safeSheets.map((sheet, index) => ({
    name: `xl/worksheets/sheet${index + 1}.xml`,
    data: encoder.encode(sheetXml(sheet)),
  }));
  const workbookXml = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>${safeSheets
    .map((sheet, index) => `<sheet name="${escapeXml(sheet.name || `sheet${index + 1}`)}" sheetId="${index + 1}" r:id="rId${index + 1}"/>`)
    .join('')}</sheets></workbook>`;
  const relsXml = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">${safeSheets
    .map((_sheet, index) => `<Relationship Id="rId${index + 1}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet${index + 1}.xml"/>`)
    .join('')}</${RELATIONSHIPS}>`;
  const contentTypes = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>${safeSheets
    .map((_sheet, index) => `<Override PartName="/xl/worksheets/sheet${index + 1}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>`)
    .join('')}</${TYPES}>`;
  const rootRels = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></${RELATIONSHIPS}>`;
  return zipFiles([
    { name: CONTENT_TYPES, data: encoder.encode(contentTypes) },
    { name: '_rels/.rels', data: encoder.encode(rootRels) },
    { name: 'xl/workbook.xml', data: encoder.encode(workbookXml) },
    { name: 'xl/_rels/workbook.xml.rels', data: encoder.encode(relsXml) },
    ...entries,
  ]);
}
