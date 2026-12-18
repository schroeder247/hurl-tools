import { hurlLiteral } from './model';

/**
 * What the response viewer attaches to a value for its context menu: a JSON value
 * (`jsonPath`) or an XML/HTML node (`xpath`). `value` is JSON-encoded; an XML element
 * with child elements has none.
 */
export interface ResponseValueContext {
    jsonPath?: string;
    xpath?: string;
    /** The XPath expression whose result is `value`, e.g. `normalize-space(/a/b)`; defaults to `string(xpath)`. */
    expr?: string | null;
    value?: string | null;
    /** A JSON object or array: its kind and size (it carries no `value`). Null on a leaf. */
    kind?: 'array' | 'object' | null;
    count?: number | null;
}

/**
 * The value at `p` in `root`, for paths as the response tree writes them:
 * `$.a`, `$['odd key']`, `$[0]`.
 */
export function valueAtPath(root: unknown, p: string): unknown {
    const step = /\.([A-Za-z_][A-Za-z0-9_]*)|\[(\d+)\]|\['((?:[^'\\]|\\.)*)'\]/y;
    step.lastIndex = p.startsWith('$') ? 1 : 0;
    let cur = root;
    while (step.lastIndex < p.length) {
        const m = step.exec(p);
        if (!m || cur === null || typeof cur !== 'object') {
            return undefined;
        }
        const key = m[1] ?? (m[2] !== undefined ? Number(m[2]) : m[3].replace(/\\'/g, "'"));
        cur = (cur as Record<string | number, unknown>)[key];
    }
    return cur;
}

/** The value a context carries, decoded. */
export function contextValue(c?: ResponseValueContext): unknown {
    try {
        return c?.value != null ? JSON.parse(c.value) : undefined;
    } catch {
        return c?.value;
    }
}

/**
 * The Hurl query that selects a context's value: `jsonpath "$.a"`, or for XML
 * `xpath "string(/a/@id)"` when the node has a text value (Hurl's XPath returns node
 * sets otherwise) and `xpath "/a"` for an element with children.
 */
export function responseQuery(c?: ResponseValueContext): string {
    const quote = (s: string) => JSON.stringify(s);
    if (c?.xpath) {
        return c.value != null ? `xpath ${quote(c.expr ?? `string(${c.xpath})`)}` : `xpath ${quote(c.xpath)}`;
    }
    return `jsonpath ${quote(c?.jsonPath ?? '$')}`;
}

/** The assert line for a context: `<query> == <value>`, or `<query> exists` for an element. */
export function responseAssert(c?: ResponseValueContext): string {
    const value = contextValue(c);
    if (c?.xpath && value === undefined) {
        return `${responseQuery(c)} exists`;
    }
    if (c?.kind === 'array') {
        return `${responseQuery(c)} count == ${c.count ?? 0}`;
    }
    if (c?.kind === 'object') {
        return `${responseQuery(c)} exists`;
    }
    return `${responseQuery(c)} == ${hurlLiteral(value)}`;
}

/** A variable name to suggest for capturing a context's value. */
export function suggestedCaptureName(c?: ResponseValueContext): string {
    const p = c?.xpath ?? c?.jsonPath ?? 'value';
    const last = p.split(/[./[\]'"@:]+/).filter((s) => s && !/^\d+$/.test(s) && s !== '$' && s !== '_').pop() ?? 'value';
    const name = last.replace(/[^A-Za-z0-9_]/g, '_');
    return /^\d/.test(name) ? `value_${name}` : name;
}
