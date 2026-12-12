use super::*;
fn test_route() -> Route {
    Route {
        provider: "fixture".into(),
        model: "local".into(),
        endpoint: "offline".into(),
        schema: norte_code_wire::catalog::WireSchema::OpenAI,
    }
}

#[test]
fn offer_is_not_authority_and_approval_cannot_replenish_spend() -> Result<(), E> {
    let mut bank = SessionBudget::default();
    let owner = PluginId::new("fixture");
    let epoch = Uuid::new_v4();
    let id = bank.offer(&owner, epoch, 7, (13, 8), test_route(), Instant::now())?;
    let slot = bank.current(id, &owner, epoch, 7)?;
    assert!(slot.transition(Phase::Reserved, Phase::CountSent).is_err());
    slot.transition(Phase::Offered, Phase::Reserved)?;
    slot.transition(Phase::Reserved, Phase::CountSent)?;
    assert!(slot.transition(Phase::Offered, Phase::Reserved).is_err());
    slot.generate(5, 8)?;
    assert!(slot.generate(5, 8).is_err());
    assert!(
        SessionBudget::default()
            .current(id, &owner, epoch, 7)
            .is_err()
    );
    Ok(())
}
#[test]
fn insufficient_or_ambiguous_generation_never_renews() -> Result<(), E> {
    let owner = PluginId::new("fixture");
    let epoch = Uuid::new_v4();
    for (input, output) in [(6, 8), (u64::MAX, 8), (5, 7)] {
        let mut bank = SessionBudget::default();
        let id = bank.offer(&owner, epoch, 7, (13, 8), test_route(), Instant::now())?;
        assert!(bank.current(id, &owner, Uuid::new_v4(), 7).is_err());
        assert!(bank.current(id, &owner, epoch, 8).is_err());
        let slot = bank.current(id, &owner, epoch, 7)?;
        slot.transition(Phase::Offered, Phase::Reserved)?;
        slot.transition(Phase::Reserved, Phase::CountSent)?;
        assert_eq!(slot.generate(input, output), Err(E::TooLarge));
        assert!(slot.generate(0, 8).is_err());
        let next = bank.offer(&owner, epoch, 7, (13, 8), test_route(), Instant::now())?;
        assert_ne!(id, next);
        assert!(bank.current(id, &owner, epoch, 7).is_err());
    }
    Ok(())
}
