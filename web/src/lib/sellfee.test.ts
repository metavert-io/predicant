import { describe, expect, it } from "vitest";
import { faucetRefusal, feeText, isSellFeeError, sellFeeFailure, sellFeeNote, sellNeedsFee } from "./sellfee";
import { friendlyErrorText } from "./send";

describe("a sell's placement fee", () => {
  it("is short when the wallet's pUSDC is below the fee, and not before the balance is read", () => {
    expect(sellNeedsFee(10_000, 0)).toBe(true);
    expect(sellNeedsFee(10_000n, 9_999)).toBe(true);
    expect(sellNeedsFee(10_000, 10_000)).toBe(false);
    expect(sellNeedsFee(10_000, null)).toBe(false);
    expect(sellNeedsFee(0, 0)).toBe(false);
  });

  it("shows the fee with the decimals it needs", () => {
    expect(feeText(10_000)).toBe("0.01");
    expect(feeText(5_000)).toBe("0.005");
    expect(feeText(1_250_000)).toBe("1.25");
  });

  it("says what selling needs and what the wallet has", () => {
    expect(sellFeeNote(10_000, 0, "pUSDC")).toBe(
      "Selling needs a small order fee of 0.01 pUSDC, paid from your wallet whether the order fills or not. This wallet has no pUSDC.",
    );
    expect(sellFeeNote(20_000, 5_000, "pUSDC")).toContain("This wallet has only 0.005 pUSDC.");
    expect(sellFeeFailure(10_000, "pUSDC")).toMatch(/^Selling needs a small order fee of 0.01 pUSDC from your wallet, and it doesn't have that much\. Nothing was sold/);
  });

  it("recognises a failed sell that couldn't pay the fee, from the chain or the gateway", () => {
    // The token program's refusal, as the app words it.
    expect(isSellFeeError(friendlyErrorText("Program log: Error: insufficient funds\ncustom program error: 0x1"), true)).toBe(true);
    // A pUSDC account that doesn't exist yet.
    expect(isSellFeeError(friendlyErrorText("Program log: AnchorError caused by account: owner_collateral. Error Code: AccountNotInitialized. Error Number: 3012. Error Message: The program expected this account to be already initialized."), true)).toBe(true);
    // The gateway's refusal to build it.
    expect(isSellFeeError("a sell pays the market's placement fee of 10000 collateral units from the owner's collateral account, which holds 0", true)).toBe(true);
    // A bare 0x1 is the fee only when the wallet has SOL.
    const bare = friendlyErrorText("custom program error: 0x1");
    expect(isSellFeeError(bare, true)).toBe(true);
    expect(isSellFeeError(bare, false)).toBe(false);
    // SOL short, or anything else, keeps its own words.
    expect(isSellFeeError(friendlyErrorText("Transfer: insufficient lamports 100, need 200"), true)).toBe(false);
    expect(isSellFeeError("You declined the request in your wallet.", true)).toBe(false);
  });

  it("puts a faucet refusal in plain words", () => {
    expect(faucetRefusal("one claim per wallet per hour: this wallet can claim again in 42 minutes")).toBe(
      "The faucet won't send to this wallet yet. One claim per wallet per hour: this wallet can claim again in 42 minutes.",
    );
    expect(faucetRefusal("the faucet's hourly allowance is used up: try again in 5 minutes")).toMatch(/^The faucet won't send to this wallet yet\. The faucet's hourly/);
    expect(faucetRefusal("this gateway has no faucet")).toBe("The faucet couldn't send: this gateway has no faucet.");
    expect(faucetRefusal("")).toBe("The faucet couldn't send right now. Try again in a minute.");
  });
});

describe("friendlyErrorText's short balances", () => {
  it("tells SOL from pUSDC", () => {
    expect(friendlyErrorText("Transfer: insufficient lamports 5, need 10")).toBe("Not enough devnet SOL for this. Get some on the Faucet page first.");
    expect(friendlyErrorText("Transaction results in an account (0) with insufficient funds for rent")).toBe("Not enough devnet SOL for this. Get some on the Faucet page first.");
    expect(friendlyErrorText("Program log: Error: insufficient funds")).toBe("Not enough pUSDC in your wallet for this. Get some on the Faucet page first.");
    expect(friendlyErrorText("custom program error: 0x1")).toBe("Not enough balance for this. Get pUSDC or devnet SOL on the Faucet page first.");
  });
});
