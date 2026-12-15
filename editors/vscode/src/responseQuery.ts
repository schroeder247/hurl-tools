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
    expr?: string;
    value?: string;
}

/** The value a context carries, decoded. */
export function contextValue(c?: ResponseValueContext): unknown {
    try {
        return c?.value !== undefined ? JSON.parse(c.value) : undefined;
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
        return c.value !== undefined ? `xpath ${quote(c.expr ?? `string(${c.xpath})`)}` : `xpath ${quote(c.xpath)}`;
    }
    return `jsonpath ${quote(c?.jsonPath ?? '$')}`;
}

/** The assert line for a context: `<query> == <value>`, or `<query> exists` for an element. */
export function responseAssert(c?: ResponseValueContext): string {
    const value = contextValue(c);
    if (c?.xpath && value === undefined) {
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
