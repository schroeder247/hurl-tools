// TripPin's read-write service keeps writes per session key in the URL. One fresh key per
// run means runs never see each other's data. hurl.run() calls inherit {{base}}.
if (!vars.has("base")) {
  vars.set("base", `${project.variables.odata}/(S(${hurl.newUuid().slice(0, 8)}))/TripPinServiceRW`);
}
