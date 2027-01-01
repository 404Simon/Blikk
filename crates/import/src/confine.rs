use std::path::Path;

use landlock::{
    ABI, AccessFs, BitFlags, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetError, RulesetStatus,
    path_beneath_rules,
};

const ABI: ABI = ABI::V3;

pub fn to_folders(writable: &[&Path]) -> Result<RulesetStatus, RulesetError> {
    restrict(writable, &[])
}

pub fn to_adding(library: &Path, writable: &[&Path]) -> Result<RulesetStatus, RulesetError> {
    restrict(writable, &[library])
}

fn restrict(writable: &[&Path], growing: &[&Path]) -> Result<RulesetStatus, RulesetError> {
    let everything = AccessFs::from_write(ABI);
    let adding: BitFlags<AccessFs> = AccessFs::MakeReg | AccessFs::MakeDir | AccessFs::Refer;
    let status = Ruleset::default()
        .handle_access(everything)?
        .create()?
        .add_rules(path_beneath_rules(writable, everything))?
        .add_rules(path_beneath_rules(growing, adding))?
        .restrict_self()?;
    Ok(status.ruleset)
}
