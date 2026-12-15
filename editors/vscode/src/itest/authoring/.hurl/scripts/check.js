/** @param {HurlAfterContext} ctx */
export async function after({ steps }) {
    const pet = steps.getPet.response.json();
    return pet;
}
