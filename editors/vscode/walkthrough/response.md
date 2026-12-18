# Explore the response

The response opens beside your file. The bar at the top shows the method, URL, status,
time and size, with actions to **open the body in an editor**, **save it**, **copy as cURL**
and **pin** the panel so the next response opens in a new tab.

Tabs: **Body**, **Headers**, **Query**, **Cookies**, **Timings**, **Asserts**, **Captures**, **cURL**.
A failed request opens on **Asserts**, with the failure first.

The body shows the way its type needs:

| Body | View |
|---|---|
| JSON | Tree with a filter, or Raw |
| XML, HTML | Tree (with XPath), Raw, HTML preview |
| Images | The image |
| Other bytes | Hex dump and **Save Body** |

Right-click any value in a JSON or XML tree to:

- **Add Assert for This Value**: writes `jsonpath "$.name" == "Ada"` into the request.
- **Capture as Variable**: adds a capture you can use in later requests.
- **Copy JSONPath** (or XPath) and **Copy Value**.
