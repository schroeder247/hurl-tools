/** @param {HurlErrorContext} ctx */
export function onError({ event }) {
    return event.canRetry ? "retry" : "continue";
}
