// The page's light, as the backend keeps it: night, day, or anything else matches the computer.
export const useLight = l => { document.documentElement.dataset.light = l === 'night' || l === 'day' ? l : 'system'; };
