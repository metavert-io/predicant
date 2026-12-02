import { createHashRouter, Link, RouterProvider } from "react-router";
import { DialogProvider } from "./components/Dialog";
import { Layout } from "./components/Layout";
import { BalancesProvider } from "./lib/balances";
import { DataProvider } from "./lib/data";
import { WalletProviders } from "./lib/wallet";
import { AgentsPage } from "./pages/Agents";
import { CreatePage } from "./pages/Create";
import { DisclaimerPage } from "./pages/Disclaimer";
import { FaucetPage } from "./pages/Faucet";
import { MarketPage } from "./pages/Market";
import { MarketsPage } from "./pages/Markets";
import { PilotPage } from "./pages/Pilot";
import { PolicyPage } from "./pages/Policy";
import { PortfolioPage } from "./pages/Portfolio";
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

// Hash routes, so the static build works from any host or IPFS gateway without rewrites.
const router = createHashRouter([
  {
    element: <Layout />,
    children: [
      { path: "/", element: <MarketsPage /> },
      { path: "/m/:address", element: <MarketPage /> },
      { path: "/create", element: <CreatePage /> },
      { path: "/portfolio", element: <PortfolioPage /> },
      { path: "/witnesses", element: <WitnessesPage /> },
      { path: "/sources", element: <SourcesPage /> },
      { path: "/agents", element: <AgentsPage /> },
      { path: "/policy", element: <PolicyPage /> },
      { path: "/pilot", element: <PilotPage /> },
      { path: "/whitepaper", element: <WhitepaperPage /> },
      { path: "/disclaimer", element: <DisclaimerPage /> },
      { path: "/faucet", element: <FaucetPage /> },
      { path: "*", element: <NotFound /> },
    ],
  },
]);

export function App() {
  return (
    <WalletProviders>
      <DialogProvider>
        <DataProvider>
          <BalancesProvider>
            <RouterProvider router={router} />
          </BalancesProvider>
        </DataProvider>
      </DialogProvider>
    </WalletProviders>
  );
}
