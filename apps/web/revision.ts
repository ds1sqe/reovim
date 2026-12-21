import { type Client } from '../../clients/gui/client.js';
import { type Rd } from '../../sdk/typescript/wire.js';
import { decodeValue, field } from '../../sdk/typescript/value.js';

/** The revision and unsaved mark in the browser status line.
 *
 * ```ts
 * // Immediately after opening a new Buffer.
 * console.assert(await revision(client, buffer) === 'r1');
 * ```
 */
export async function revision(client: Client, buffer: Rd): Promise<string> {
  const [method, bytes] =
    await client.callByName(buffer, 'current', new Uint8Array());
  const current = decodeValue(method.output, bytes);
  const head = current && field(current, 'head');
  const published = current && field(current, 'published');
  const mark = head?.kind === 'big' && published?.kind === 'big'
    && head.value !== published.value ? '[+]' : '';
  return `r${head?.kind === 'big' ? head.value : '?'}${mark}`;
}
