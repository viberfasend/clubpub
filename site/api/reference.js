// Renders the generated OpenAPI document with the self-hosted Redoc bundle.
// disableTelemetry: Redoc 3 reports usage to its vendor unless told not to;
// the page's Content-Security-Policy blocks remote requests as well.
import { init } from "./redoc.standalone.js";

const target = document.getElementById("redoc");
target.replaceChildren();
init(
  "reference.json",
  {
    disableTelemetry: true,
    typeOfUsage: "html",
    router: "hash",
    hideDownloadButtons: true,
    navigation: { actions: { hide: true } },
  },
  target,
);
