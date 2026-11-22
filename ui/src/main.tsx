import { render } from "solid-js/web";
import App from "./App";
import "@fontsource-variable/inter";
import "./theme.css";
import "./app.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root element");

render(() => <App />, root);
