/**
 * JSON for display. JavaScript numbers keep about 15 digits, so an id such as
 * 12345678901234567890 would come out as another number. Pure, so it is unit tested
 * without VS Code.
 */

/** What V8 adds to JSON for numbers as they are written (Node 21+, VS Code 1.90+). */
const Json = JSON as JSON & {
    rawJSON?: (text: string) => unknown;
    isRawJSON?: (value: unknown) => value is { rawJSON: string };
};

/** A number JavaScript can't hold may be in the text: many digits, or a big exponent. */
const LONG_NUMBER = /\d[\d.]{15}|\d[eE][+-]?\d{2}/;

/** Whether reading `source` as a JavaScript number gives another number. */
function loses(source: string, value: number): boolean {
    if (!Number.isFinite(value)) {
        return true;
    }
    if (/^-?\d+$/.test(source)) {
        return !Number.isSafeInteger(value);
    }
    const digits = (s: string) => s.replace(/[eE].*$/, '').replace(/[-.]/g, '').replace(/^0+|0+$/g, '');
    return digits(source).length > 15 && digits(source) !== digits(String(value));
}

/**
 * `JSON.parse`, with each number that JavaScript can't hold kept as it is written:
 * `JSON.stringify` writes it back exactly, and `numberText` gives its text.
 */
export function parseJson(text: string): unknown {
    const raw = Json.rawJSON;
    if (!raw || !LONG_NUMBER.test(text)) {
        return JSON.parse(text);
    }
    const revive = (_key: string, value: unknown, context?: { source?: string }) =>
        typeof value === 'number' && context?.source !== undefined && loses(context.source, value) ? raw(context.source) : value;
    return JSON.parse(text, revive as (key: string, value: unknown) => unknown);
}

/** The text of a number from `parseJson`, or undefined when `value` isn't a number. */
export function numberText(value: unknown): string | undefined {
    if (typeof value === 'number') {
        return String(value);
    }
    return Json.isRawJSON?.(value) ? value.rawJSON : undefined;
}
