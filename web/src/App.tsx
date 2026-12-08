import { createHashRouter, Link, RouterProvider, useRouteError } from "react-router";
import { DialogProvider } from "./components/Dialog";
import { MyPositionsProvider } from "./components/MyPosition";
import { Layout } from "./components/Layout";
import { BalancesProvider } from "./lib/balances";
import { DataProvider } from "./lib/data";
import { isStaleBuildError, reloadForNewBuild } from "./lib/stale";
import { TimeZoneProvider } from "./lib/timezone";
import { BadgesProvider } from "./lib/useBadges";
import { WalletProviders } from "./lib/wallet";
import { AgentsPage } from "./pages/Agents";
import { BuildPage } from "./pages/Build";
import { CreatePage } from "./pages/Create";
import { DisclaimerPage } from "./pages/Disclaimer";
import { FaucetPage } from "./pages/Faucet";
import { GetInvolvedPage } from "./pages/GetInvolved";
import { MarketPage } from "./pages/Market";
import { MarketsPage } from "./pages/Markets";
import { LivePage } from "./pages/Live";
import { PilotPage } from "./pages/Pilot";
import { PolicyPage } from "./pages/Policy";
import { PortfolioPage } from "./pages/Portfolio";
import { RewardsPage } from "./pages/Rewards";
import { SourcesPage, WitnessesPage } from "./pages/Witnesses";
import { WhitepaperPage } from "./pages/Whitepaper";

function NotFound() {
  return (
    <div className="wrap py-20">
      <h1 className="text-[40px]">Nothing at this address</h1>
      <p className="mt-3 text-soft">The page you asked for is not part of Predicant.</p>
      <Link to="/" className="btn btn--secondary mt-6">
        See open markets
      </Link>
    </div>
  );
}

function RouteError() {
  const err = useRouteError();
  const stale = isStaleBuildError(err);
  const reloading = stale && reloadForNewBuild();
  if (reloading) return <div className="wrap py-20 text-soft">Loading the latest version…</div>;
  return (
    <div className="wrap py-20">
      <h1 className="text-[40px]">{stale ? "This page was updated" : "Something went wrong on this page"}</h1>
      <p className="mt-3 max-w-[60ch] text-soft">
        {stale
          ? "A new version of Predicant went live while this tab was open. Reload to get it."
          : `${err instanceof Error ? err.message : "An unexpected error."} Reloading usually fixes it; nothing on-chain was affected.`}
      </p>
      <div className="mt-6 flex gap-3">
        <button type="button" className="btn btn--primary" onClick={() => window.location.reload()}>
          Reload
        </button>
        <a href="#/" className="btn btn--secondary">
          Markets
        </a>
      </div>
    </div>
  );
}

// Hash routes, so the static build works from any host or IPFS gateway without rewrites.
const router = createHashRouter([
  {
    element: <Layout />,
    errorElement: <RouteError />,
    children: [
      { path: "/", element: <MarketsPage /> },
      { path: "/markets", element: <MarketsPage listOnly /> },
      { path: "/m/:address", element: <MarketPage /> },
      { path: "/live", element: <LivePage /> },
      { path: "/create", element: <CreatePage /> },
      { path: "/portfolio", element: <PortfolioPage /> },
      { path: "/rewards", element: <RewardsPage /> },
      { path: "/witnesses", element: <WitnessesPage /> },
      { path: "/sources", element: <SourcesPage /> },
      { path: "/agents", element: <AgentsPage /> },
      { path: "/build", element: <BuildPage /> },
      { path: "/get-involved", element: <GetInvolvedPage /> },
      { path: "/policy", element: <PolicyPage /> },
      { path: "/pilot", element: <PilotPage /> },
      { path: "/whitepaper", element: <WhitepaperPage /> },
      { path: "/disclaimer", element: <DisclaimerPage /> },
      { path: "/faucet", element: <FaucetPage /> },
      // The Health page is the one big page few visitors open: loaded on the way there.
      { path: "/health", lazy: async () => ({ Component: (await import("./pages/Health")).HealthPage }) },
      { path: "*", element: <NotFound /> },
    ],
  },
]);

export function App() {
  return (
    <TimeZoneProvider>
      <WalletProviders>
        <DialogProvider>
          <DataProvider>
            <BalancesProvider>
              <BadgesProvider>
                <MyPositionsProvider>
                  <RouterProvider router={router} />
                </MyPositionsProvider>
              </BadgesProvider>
            </BalancesProvider>
          </DataProvider>
        </DialogProvider>
      </WalletProviders>
    </TimeZoneProvider>
  );
}
