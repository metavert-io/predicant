use anchor_lang::prelude::*;

#[error_code]
pub enum PredicantError {
    #[msg("The event spec does not hash to this market's event id")]
    EventIdMismatch,
    #[msg("Close time must leave at least a minute of trading and be within 5 years")]
    BadCloseTime,
    #[msg("Liquidity parameter b is too small")]
    LiquidityTooSmall,
    #[msg("Opening price must be between 100 and 9900 basis points")]
    BadOpeningPrice,
    #[msg("Fee must be at most 700 basis points")]
    FeeTooHigh,
    #[msg("Batch length must be between 5 and 150 slots")]
    BadBatchLength,
    #[msg("Rule parameters are invalid")]
    BadRule,
    #[msg("Trading has closed for this market")]
    TradingClosed,
    #[msg("This is not the batch that is open for orders")]
    WrongBatch,
    #[msg("The batch is full; wait for the next one")]
    BatchFull,
    #[msg("Order size must be positive")]
    ZeroAmount,
    #[msg("The batch is still collecting orders")]
    BatchStillOpen,
    #[msg("Batches must be cleared in order")]
    ClearOutOfOrder,
    #[msg("The batch was already cleared")]
    AlreadyCleared,
    #[msg("An included order's limit is not met at the clearing price")]
    LimitNotMet,
    #[msg("Only the orders with the strictest limits may be left out of a batch")]
    BadExclusion,
    #[msg("The market would not be able to pay every winning share")]
    Insolvent,
    #[msg("The batch has not been cleared yet")]
    NotCleared,
    #[msg("This order was already claimed")]
    AlreadyClaimed,
    #[msg("Account does not belong to the order's owner")]
    WrongOwner,
    #[msg("Not every order has been claimed")]
    ClaimsOutstanding,
    #[msg("The market has not closed yet")]
    NotClosed,
    #[msg("This rule is settled by a different instruction")]
    WrongRule,
    #[msg("Not a verified Pyth price update")]
    BadPriceUpdate,
    #[msg("Price update is for a different feed")]
    WrongFeed,
    #[msg("Price update exponent does not match the rule")]
    WrongExponent,
    #[msg("Price update was published before close")]
    PublishedBeforeClose,
    #[msg("Price update was published after the observation window")]
    PublishedTooLate,
    #[msg("Price confidence interval is too wide")]
    ConfidenceTooWide,
    #[msg("An observation published earlier (or at the same time) already exists")]
    NotEarlier,
    #[msg("Observed account does not match the rule")]
    WrongObservedAccount,
    #[msg("Observed account is not an SPL token account or mint")]
    NotTokenAccount,
    #[msg("The market is already settled")]
    AlreadySettled,
    #[msg("The market is not settled yet")]
    NotSettled,
    #[msg("The challenge window is still open")]
    ChallengeWindowOpen,
    #[msg("There is no observation yet, and the observation window has not passed")]
    NothingToSettle,
    #[msg("Every batch must be cleared before settlement")]
    BatchesOutstanding,
    #[msg("Only the market creator may do this")]
    NotCreator,
    #[msg("Not enough tokens")]
    InsufficientTokens,
    #[msg("Arithmetic overflow")]
    Overflow,
    #[msg("Wrong phase for this action")]
    WrongPhase,
    #[msg("Bond is too small")]
    BondTooSmall,
    #[msg("The vote does not match its commitment")]
    BadReveal,
    #[msg("Invalid outcome")]
    BadOutcome,
    #[msg("The market's security budget is full")]
    SecurityBudgetFull,
    #[msg("Nothing to claim")]
    NothingToClaim,
    #[msg("An observation of on-chain state must be alone in its transaction")]
    ObservationNotAlone,
    #[msg("Collateral must be a classic SPL token mint")]
    UnsupportedCollateral,
    #[msg("A witness signature is malformed or does not verify")]
    BadSignature,
    #[msg("This witness is not registered, is unbonding, or was slashed")]
    WitnessInactive,
    #[msg("The statement does not match the market's rule")]
    StatementMismatch,
    #[msg("The statement's check did not hold")]
    CheckDidNotHold,
    #[msg("The statement was fetched outside the allowed window")]
    StatementTooOld,
    #[msg("Not enough distinct listed witnesses signed")]
    NotEnoughWitnesses,
    #[msg("The two statements do not contradict each other")]
    NoEquivocation,
    #[msg("The stake is still locked")]
    StakeLocked,
    #[msg("Questions decided by votes are retired; use a web-proof market")]
    QuestionsRetired,
    #[msg("a listed witness doesn't take obligations that far ahead")]
    WitnessHorizon,
    #[msg("order fee is below the minimum")]
    OrderFeeTooLow,
    #[msg("token supply and balance markets are retired: a bundle can stage the value around the reading")]
    TokenStateRetired,
    #[msg("a buy limit can't exceed what the shares could cost")]
    BadLimit,
    #[msg("an order can be at most 1,000,000,000 base units of shares; split bigger trades")]
    OrderTooLarge,
    #[msg("collateral with more than 6 decimals isn't supported")]
    TooManyDecimals,
    #[msg("a price market opens only after witnesses show the token's daily volume meets the minimum, recently")]
    VolumeNotChecked,
    #[msg("the token's witnessed price doesn't agree with the Pyth feed")]
    PriceMismatch,
    #[msg("a price market opens only with a fresh verified opening price")]
    OpenPriceMissing,
    #[msg("price markets list only feeds whose token the program knows; this feed isn't paired with that mint")]
    FeedNotForMint,
    #[msg("no such reading time: price markets take readings at close, +30 s and +60 s")]
    BadReadingSlot,
    #[msg("a before-deadline YES can't be challenged: its readings already show the condition held at that moment")]
    NotChallengeable,
    #[msg("a market takes 1 to 3 tags")]
    BadTagCount,
    #[msg("a tag is 1 to 24 characters")]
    BadTagLength,
    #[msg("a tag uses only letters, digits and hyphens")]
    BadTagCharacter,
    #[msg("a tag can't start or end with a hyphen or have two in a row")]
    BadTagHyphen,
    #[msg("the same tag appears twice (tags are case-insensitive)")]
    DuplicateTag,
    #[msg("a web market opens with a SOL/USD price published in the last 10 minutes, to value its witnesses' stake")]
    StakePriceStale,
    #[msg("a web market opens with the SOL/USD price account and its listed witnesses, in order")]
    StakeAccountsMissing,
    #[msg("fewer of the listed witnesses can attest than the market needs to settle")]
    StakeQuorumMissing,
    #[msg("the listed witnesses' stake is too small for this market's liquidity: at 20 times their stake it couldn't take a single order")]
    StakeTooSmall,
    #[msg("readings from while trading could still happen must be posted within 30 seconds of being fetched; fetch them again and post right away")]
    EvidenceTooOldWhileTrading,
    #[msg("this batch fills 30 seconds after its last order, so any evidence of the result fetched before then can still refund it; try again shortly")]
    BatchWaitingForEvidenceWindow,
}
