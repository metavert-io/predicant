import { Scales } from "@phosphor-icons/react";
import { Link } from "react-router";

const SECTIONS: Array<[string, string[]]> = [
  [
    "Experimental Application",
    [
      "This application is an experimental blockchain-based prediction market developed for educational, research and hackathon demonstration purposes.",
      "The application operates exclusively on Solana Devnet and uses test SOL obtained through faucet mechanisms, together with a test USDC token (pUSDC) from the application's own devnet faucet. Devnet SOL and the test USDC token have no intended monetary value, cannot be redeemed for fiat currency or mainnet digital assets, and do not represent a financial instrument or investment.",
      "All predictions, wagers, balances and settlements are simulated. No real-money betting, deposits, withdrawals or financial transactions are supported.",
    ],
  ],
  [
    "No Financial or Gambling Services",
    [
      "This application is not a commercial gambling service, sportsbook, financial exchange, derivatives exchange, investment platform or money transmission service.",
      "Nothing on this website constitutes financial, investment, legal, tax or gambling advice, or an offer or solicitation to purchase any financial instrument or digital asset.",
    ],
  ],
  [
    "No Real-Value Rewards",
    [
      "Test network balances are experimental and cannot be exchanged for real-world monetary value through this application. No monetary or digital asset prizes are awarded based on simulated betting activity.",
    ],
  ],
  [
    "Experimental Software",
    [
      'The application and its smart contracts are experimental and may contain bugs, vulnerabilities, inaccuracies or interruptions. They are provided on an "AS IS" and "AS AVAILABLE" basis without warranties of any kind.',
      "Users should not rely on this application for financial or commercial purposes.",
    ],
  ],
  [
    "Future Development",
    [
      "Any future deployment involving mainnet assets, real-money transactions, redeemable tokens, liquidity incentives or economically valuable rewards would be subject to separate legal, regulatory and compliance assessments. No such functionality is promised or guaranteed.",
    ],
  ],
  [
    "Forward-Looking Statements",
    [
      "Any descriptions of proposed features, development plans, integrations, partnerships or future functionality are forward-looking statements. They reflect current intentions and assumptions, are subject to risks and uncertainties, and may not materialize. No guarantee is made that any proposed feature or development milestone will be implemented.",
    ],
  ],
  [
    "Jurisdictional Notice",
    [
      "The application is intended solely as a testnet demonstration. Access to this application does not imply that any future commercial implementation would be authorized or lawful in any particular jurisdiction.",
    ],
  ],
];

export function DisclaimerPage() {
  return (
    <div className="wrap pb-8 pt-10">
      <header className="enter max-w-[820px]">
        <p className="label flex items-center gap-2">
          <Scales size={16} aria-hidden /> Legal
        </p>
        <h1 className="mt-3 text-[40px] leading-[1.05] sm:text-[56px]">Legal Disclaimer</h1>
        <p className="mt-4 text-[15px] text-muted">Last updated: December 2, 2026</p>
      </header>

      <article className="paper mt-10">
        {SECTIONS.map(([heading, paras]) => (
          <section key={heading}>
            <h2>{heading}</h2>
            {paras.map((p) => (
              <p key={p.slice(0, 32)}>{p}</p>
            ))}
          </section>
        ))}
        <section>
          <h2>Terms of Use</h2>
          <p>
            Additional terms of use are included in the{" "}
            <a className="link" href="https://metavert.io/terms-of-service" target="_blank" rel="noopener noreferrer">
              Terms of Service
            </a>{" "}
            on metavert.io.
          </p>
        </section>
        <p className="mt-10 border-t border-line pt-6">
          For additional information, please refer to the project's{" "}
          <Link className="link" to="/whitepaper">
            white paper
          </Link>{" "}
          and its{" "}
          <Link className="link" to="/whitepaper?section=legal-notices">
            complete legal disclaimer
          </Link>
          .
        </p>
      </article>
    </div>
  );
}
