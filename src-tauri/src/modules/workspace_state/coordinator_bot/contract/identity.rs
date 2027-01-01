#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SpaceKey {
    pub id: String,
    pub root: String,
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Owner {
    Terminal(u32),
    Bot(SpaceKey, u64),
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct TurnKey {
    pub space: SpaceKey,
    pub activation: u64,
    pub generation: u64,
    pub turn: String,
}
