/** @param {HurlBeforeContext} ctx */
export function before({ vars }) {
    vars.set('sig', 'signed');
}
