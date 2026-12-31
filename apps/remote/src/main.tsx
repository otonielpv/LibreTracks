import React from "react";
import ReactDOM from "react-dom/client";

import { loadDownloadedLanguages } from "./i18n";
import { loadLayoutLibrary } from "./layoutLibraryStore";
import "./styles.css";
import "./faders.css";
import "./layoutPicker.css";
import "./lyricsSheets.css";

// `App` is imported afterwards on purpose: its modules read their texts as
// they load, so a downloaded language has to be registered by then.
void Promise.all([loadDownloadedLanguages(), loadLayoutLibrary()])
  .then(() => import("./App"))
  .then(({ App }) => {
    ReactDOM.createRoot(document.getElementById("root")!).render(
      <React.StrictMode>
        <App />
      </React.StrictMode>,
    );
  });
