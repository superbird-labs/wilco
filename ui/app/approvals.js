// The person's one approval switch for all of Wilco, as wilco-core's Approvals::label says it
// (a Rust test keeps them the same): its icon and words.
export const APPROVALS = { risky: ['shield', 'Ask for risky'], all: ['box', 'Approve all'] };
export const flipped = a => (a === 'all' ? 'risky' : 'all');
