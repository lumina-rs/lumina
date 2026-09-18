//! Longest Increasing Subsequence (LIS) algorithm.
//!
//! Used by the keyed collection diffing system to determine which items
//! in a reordered list can stay in place vs which need to be moved.
//! Items in the LIS don't need to be moved; items not in the LIS are
//! moved to their correct position.
//!
//! The algorithm is O(n log n) using patience sorting.

/// Given a sequence of old indices, returns the indices into the sequence
/// that form the longest strictly increasing subsequence.
///
/// # Examples
///
/// ```ignore
/// // [0, 1, 2, 3, 4] — sorted, LIS is the whole array
/// assert_eq!(longest_increasing_subsequence(&[0, 1, 2, 3, 4]), vec![0, 1, 2, 3, 4]);
///
/// // [4, 3, 2, 1, 0] — reversed, LIS is any single element
/// assert_eq!(longest_increasing_subsequence(&[4, 3, 2, 1, 0]).len(), 1);
/// ```
pub fn longest_increasing_subsequence(arr: &[usize]) -> Vec<usize> {
    if arr.is_empty() {
        return Vec::new();
    }

    let n = arr.len();
    // tails[i] = index into arr of the smallest tail element for increasing
    // subsequence of length i+1
    let mut tails: Vec<usize> = Vec::with_capacity(n);
    // predecessor[i] = index into arr of the element before arr[i] in the LIS
    let mut predecessor: Vec<usize> = vec![0; n];

    for i in 0..n {
        // Binary search for the position where arr[i] should go
        let pos = tails.partition_point(|&tail_idx| arr[tail_idx] < arr[i]);

        if pos == tails.len() {
            tails.push(i);
        } else {
            tails[pos] = i;
        }

        predecessor[i] = if pos > 0 { tails[pos - 1] } else { i };
    }

    // Reconstruct the LIS by following predecessors from the last element
    let mut result = Vec::with_capacity(tails.len());
    let Some(&last) = tails.last() else {
        return result;
    };
    let mut idx = last;
    for _ in 0..tails.len() {
        result.push(idx);
        if predecessor[idx] == idx {
            break;
        }
        idx = predecessor[idx];
    }

    result.reverse();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lis_empty() {
        assert_eq!(longest_increasing_subsequence(&[]), Vec::<usize>::new());
    }

    #[test]
    fn lis_single() {
        assert_eq!(longest_increasing_subsequence(&[0]), vec![0]);
    }

    #[test]
    fn lis_sorted() {
        let result = longest_increasing_subsequence(&[0, 1, 2, 3, 4]);
        assert_eq!(result.len(), 5);
        // Verify it's actually increasing
        for [a, b] in result.array_windows() {
            assert!(a < b);
        }
    }

    #[test]
    fn lis_reversed() {
        let result = longest_increasing_subsequence(&[4, 3, 2, 1, 0]);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn lis_insert_at_head() {
        // New item at head, old items [0,1,2,3] shifted right
        // arr represents old indices: [NONE, 0, 1, 2, 3]
        // We only pass the existing items' old indices
        let result = longest_increasing_subsequence(&[0, 1, 2, 3]);
        assert_eq!(result.len(), 4); // All form LIS — none need to move
    }

    #[test]
    fn lis_insert_at_tail() {
        let result = longest_increasing_subsequence(&[0, 1, 2, 3]);
        assert_eq!(result.len(), 4);
    }

    #[test]
    fn lis_move_last_to_front() {
        // [e, a, b, c, d] where old order was [a=0, b=1, c=2, d=3, e=4]
        // Old indices for new order: [4, 0, 1, 2, 3]
        let result = longest_increasing_subsequence(&[4, 0, 1, 2, 3]);
        // LIS is [0, 1, 2, 3] (indices 1..=4 in the input)
        assert_eq!(result.len(), 4);
        // The values at result indices should be strictly increasing
        let arr = [4, 0, 1, 2, 3];
        for &[a, b] in result.array_windows() {
            assert!(arr[a] < arr[b]);
        }
    }

    #[test]
    fn lis_interleaved() {
        // [0, 2, 1, 3] — LIS is [0, 2, 3] or [0, 1, 3]
        let result = longest_increasing_subsequence(&[0, 2, 1, 3]);
        assert_eq!(result.len(), 3);
        let arr = [0, 2, 1, 3];
        for &[a, b] in result.array_windows() {
            assert!(arr[a] < arr[b]);
        }
    }

    #[test]
    fn lis_all_same() {
        // [5, 5, 5, 5] — strictly increasing means LIS = 1
        let result = longest_increasing_subsequence(&[5, 5, 5, 5]);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn lis_two_elements_increasing() {
        let result = longest_increasing_subsequence(&[3, 7]);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn lis_two_elements_decreasing() {
        let result = longest_increasing_subsequence(&[7, 3]);
        assert_eq!(result.len(), 1);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// The result must be a valid increasing subsequence of the input.
        #[test]
        fn lis_result_is_increasing(
            arr in prop::collection::vec(0_usize..1000, 0..200),
        ) {
            let result = longest_increasing_subsequence(&arr);

            // Result indices must be in bounds
            for &idx in &result {
                prop_assert!(idx < arr.len(), "Index {} out of bounds (len {})", idx, arr.len());
            }

            // Result indices must be strictly increasing (ordered positions)
            for &[a, b] in result.array_windows() {
                prop_assert!(a < b,
                    "Indices not strictly increasing: {} >= {}", a, b);
            }

            // Values at result indices must be strictly increasing
            for &[a, b] in result.array_windows() {
                prop_assert!(arr[a] < arr[b],
                    "Values not strictly increasing: {} >= {}", arr[a], arr[b]);
            }
        }

        /// The result must be maximal — no longer increasing subsequence exists.
        /// Verify by checking against a brute-force O(n²) DP solution.
        #[test]
        fn lis_result_is_maximal(
            arr in prop::collection::vec(0_usize..100, 0..50),
        ) {
            let result = longest_increasing_subsequence(&arr);
            let expected_len = lis_length_dp(&arr);
            prop_assert_eq!(result.len(), expected_len,
                "LIS length {} != DP reference length {} for {:?}", result.len(), expected_len, arr);
        }

        /// For a sorted input with unique elements, the LIS is the entire array.
        #[test]
        fn lis_of_sorted_is_identity(
            len in 0_usize..200,
        ) {
            let arr: Vec<usize> = (0..len).collect();
            let result = longest_increasing_subsequence(&arr);
            prop_assert_eq!(result.len(), len);
        }

        /// Inserting one element into a sorted array produces LIS of at least length n.
        #[test]
        fn lis_insert_into_sorted(
            len in 1_usize..100,
            insert_pos in 0_usize..101,
            insert_val in 0_usize..200,
        ) {
            let mut arr: Vec<usize> = (0..len).collect();
            let pos = insert_pos.min(arr.len());
            arr.insert(pos, insert_val);
            let result = longest_increasing_subsequence(&arr);
            // LIS must be at least len (the original sorted subsequence survives)
            prop_assert!(result.len() >= len,
                "LIS length {} < original sorted length {} after insert", result.len(), len);
        }
    }

    /// O(n²) DP reference implementation for verifying the O(n log n) algorithm.
    fn lis_length_dp(arr: &[usize]) -> usize {
        if arr.is_empty() {
            return 0;
        }
        let mut dp = vec![1_usize; arr.len()];
        for i in 1..arr.len() {
            for j in 0..i {
                if arr[j] < arr[i] {
                    dp[i] = dp[i].max(dp[j] + 1);
                }
            }
        }
        *dp.iter().max().unwrap_or(&0)
    }
}
