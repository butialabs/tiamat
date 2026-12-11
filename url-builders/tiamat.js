/**
 * Tiamat URL builder: Node.js
 *
 *   import { Tiamat } from './tiamat.js';
 *   const t = new Tiamat('https://i.site.com', process.env.TIAMAT_KEY, process.env.TIAMAT_SALT);
 *   console.log(t.url('uploads/photo.jpg', ['rs:fill:600:400', 'g:face'], 'webp'));
 */
import { createCipheriv, createHmac } from 'node:crypto';

export class Tiamat {
  #base;
  #key;
  #salt;
  #encKey;

  constructor(base, keyHex, saltHex, encKeyHex = null) {
    this.#base = base.replace(/\/+$/, '');
    this.#key = Buffer.from(keyHex, 'hex');
    this.#salt = Buffer.from(saltHex, 'hex');
    this.#encKey = encKeyHex ? Buffer.from(encKeyHex, 'hex') : null;
  }

  url(path, options = [], format = null) {
    path = path.replace(/^\/+/, '');
    let source;
    if (this.#encKey) {
      source = 'enc/' + this.#encrypt(path);
    } else {
      source = path.split('/').map(rawurlencode).join('/');
      if (/^[a-z_]+:/.test(source)) source = 'plain/' + source;
    }
    if (format) source += '@' + format;
    const signed = '/' + [...options, source].join('/');
    const sig = b64(createHmac('sha256', this.#key).update(this.#salt).update(signed).digest());
    return `${this.#base}/${sig}${signed}`;
  }

  #encrypt(path) {
    const nonce = createHmac('sha256', this.#encKey)
      .update('tiamat-path-nonce\0')
      .update(path)
      .digest()
      .subarray(0, 12);
    const c = createCipheriv('aes-256-gcm', this.#encKey, nonce);
    const data = Buffer.concat([c.update(path, 'utf8'), c.final()]);
    return b64(Buffer.concat([nonce, data, c.getAuthTag()]));
  }
}

const rawurlencode = (s) =>
  encodeURIComponent(s).replace(/[!'()*]/g, (ch) => '%' + ch.charCodeAt(0).toString(16).toUpperCase());

const b64 = (buf) => buf.toString('base64url');
