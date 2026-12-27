import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, Route, Routes } from "react-router";
import "./styles.css";
import { SessionProvider, useSession } from "./auth";
import { Shell } from "./ui";
import { Login } from "./pages/Login";
import { Overview } from "./pages/Overview";
import { Project } from "./pages/Project";
import { Application } from "./pages/Application";
import { ConsumerPage } from "./pages/ConsumerPage";
import { Account, Audit, NotFound, Users } from "./pages/Admin";

function App() {
  const { user, loading } = useSession();
  if (loading)
    return (
      <p className="muted center" role="status">
        Loading…
      </p>
    );
  if (!user) return <Login />;
  return (
    <Routes>
      <Route element={<Shell />}>
        <Route index element={<Overview />} />
        <Route path="p/:project" element={<Project />} />
        <Route path="p/:project/:app" element={<Application />} />
        <Route path="p/:project/:app/:env" element={<Application />} />
        <Route path="p/:project/:app/:env/consumers/:id" element={<ConsumerPage />} />
        <Route path="audit" element={<Audit />} />
        <Route path="account" element={<Account />} />
        <Route path="users" element={<Users />} />
        <Route path="*" element={<NotFound />} />
      </Route>
    </Routes>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <BrowserRouter>
      <SessionProvider>
        <App />
      </SessionProvider>
    </BrowserRouter>
  </StrictMode>,
);
